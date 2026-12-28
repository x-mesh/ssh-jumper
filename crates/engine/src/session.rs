use std::collections::VecDeque;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use ipnet::Ipv4Net;

use ssh_jumper_core::accounting::{BucketSnapshot, Table};
use ssh_jumper_core::cidr::{self, CidrError, ValidatedSet};
use ssh_jumper_core::hostnames::HostNames;
use ssh_jumper_core::i18n::L10n;
use ssh_jumper_core::ipc::{ErrorCode, MAX_EXCLUDE};
use ssh_jumper_core::latency::Latency;
use ssh_jumper_core::logbuf::Level;
use ssh_jumper_core::profile::{Forward, SshConfig};
use ssh_jumper_core::ssh_args::{self, FirstHop};
use ssh_jumper_core::state::{Action, Event, ReconnectPolicy, State, transition};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;

use crate::LogFn;
use crate::dns::DnsRelay;
use crate::helper_client::{HelperClient, HelperError};
use crate::latency::{self, PROBE_INTERVAL, PROBE_TIMEOUT, SharedLatency};
use crate::proxy::{Proxy, SharedTable};
use crate::ssh::{self, EventFn, SshEvent, Supervisor};

pub const MAX_HOP_DEPTH: usize = 8;
const HELPER_CONNECT_ATTEMPTS: u32 = 100;
const HELPER_CONNECT_INTERVAL: Duration = Duration::from_millis(100);
const SOURCE: &str = "session";
/// 서버의 ssh 포트를 프로필이 비워 둘 때(0) 쓰는 기본값.
const DEFAULT_SSH_PORT: u16 = 22;
/// 다른 프로그램이 pf를 바꿨는지 보는 주기. 검사 동안 헬퍼가 natlook을 처리하지 못해 새 연결이
/// 잠깐 기다리므로 짧게 잡지 않는다.
pub const PF_CHECK_INTERVAL: Duration = Duration::from_secs(20);

/// 다른 프로그램이 pf를 바꿔 걸어 둔 규칙이 동작하지 않는다는 경고. 없으면 `None`.
pub type SharedPfWarning = Arc<Mutex<Option<L10n>>>;

/// 충돌로 볼 헬퍼 응답 코드. `PfctlFailed`처럼 검사 자체가 실패한 경우는 경고하지 않는다.
fn is_pf_conflict(code: ErrorCode) -> bool {
    matches!(
        code,
        ErrorCode::PfDisabled | ErrorCode::RulesMissing | ErrorCode::AnchorDetached | ErrorCode::LoSkip
    )
}

/// 관리자 권한 헬퍼를 접속할 수 있게 준비한다.
/// 구현은 헬퍼 소켓에 접속해 보지 않는다. 소켓 활성화에서는 접속이 헬퍼를 띄운다.
pub trait HelperLauncher: Send + Sync + 'static {
    fn launch(&self) -> impl Future<Output = Result<(), L10n>> + Send;
}

#[derive(Debug, Clone)]
pub struct SessionConfig {
    pub ssh_path: PathBuf,
    pub helper_socket: PathBuf,
    /// ssh `-D`가 열 내부 SOCKS 포트. 세션 동안 고정이다.
    pub socks_port: u16,
}

/// 검증을 마친 도메인별 DNS 설정.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DnsParams {
    pub server: SocketAddrV4,
    pub domains: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct ConnectParams {
    pub ssh: SshConfig,
    pub forwards: Vec<Forward>,
    /// 켜진 대역만 담는다.
    pub cidrs: Vec<String>,
    /// 켜진 대역 안에서 터널로 보내지 않을 대역.
    pub exclude: Vec<String>,
    pub dns: Option<DnsParams>,
    pub reconnect: ReconnectPolicy,
}

type Ack = oneshot::Sender<()>;

enum Msg {
    Connect(ConnectParams, Ack),
    Disconnect(Ack),
    SetEnabled(ValidatedSet, Ack),
    Ssh(u64, SshEvent),
    Retry(u64),
    CheckPf,
    ReleaseHelper(Ack),
}

pub struct Session {
    tx: mpsc::UnboundedSender<Msg>,
    state: watch::Receiver<State>,
    table: SharedTable,
    names: Arc<HostNames>,
    latency: SharedLatency,
    pf_warning: SharedPfWarning,
    task: JoinHandle<()>,
    pf_ticker: JoinHandle<()>,
}

fn empty_set() -> ValidatedSet {
    ValidatedSet {
        nets: Vec::new(),
        warnings: Vec::new(),
    }
}

impl Session {
    pub fn start<L: HelperLauncher>(config: SessionConfig, launcher: L, log: LogFn) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let (state_tx, state) = watch::channel(State::Disconnected);
        let table: SharedTable = Arc::new(RwLock::new(Arc::new(Table::new(&[]))));
        let names = Arc::new(HostNames::default());
        let latency: SharedLatency = Arc::new(Mutex::new(Latency::Pending));
        let pf_warning: SharedPfWarning = Arc::default();
        let actor = Actor {
            cfg: config,
            launcher,
            log,
            tx: tx.clone(),
            state: State::Disconnected,
            state_tx,
            epoch: 0,
            params: None,
            enabled: empty_set(),
            table: table.clone(),
            names: names.clone(),
            latency: latency.clone(),
            pf_warning: pf_warning.clone(),
            prober: None,
            helper: None,
            proxy: None,
            supervisor: None,
            exclude: Vec::new(),
            installed: false,
            relay: None,
            resolvers_set: None,
        };
        let task = tokio::spawn(actor.run(rx));
        let ticker_tx = tx.clone();
        let pf_ticker = tokio::spawn(async move {
            let mut ticks = tokio::time::interval(PF_CHECK_INTERVAL);
            ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            ticks.tick().await;
            loop {
                ticks.tick().await;
                if ticker_tx.send(Msg::CheckPf).is_err() {
                    break;
                }
            }
        });
        Self {
            tx,
            state,
            table,
            names,
            latency,
            pf_warning,
            task,
            pf_ticker,
        }
    }

    pub fn state(&self) -> State {
        self.state.borrow().clone()
    }

    /// 연결된 동안 마지막으로 잰 터널 왕복 시간.
    pub fn latency(&self) -> Latency {
        *self.latency.lock().expect("지연 잠금이 오염되었습니다")
    }

    /// 걸어 둔 규칙을 다른 프로그램이 무력화했으면 그 사유. 규칙이 없으면 늘 `None`이다.
    pub fn pf_warning(&self) -> Option<L10n> {
        self.pf_warning.lock().expect("pf 경고 잠금이 오염되었습니다").clone()
    }

    pub fn subscribe(&self) -> watch::Receiver<State> {
        self.state.clone()
    }

    /// IP 행에는 DNS 릴레이가 본 이름을 붙인다.
    pub fn snapshot(&self) -> Vec<BucketSnapshot> {
        let mut buckets = self.table.read().expect("집계표 잠금이 오염되었습니다").snapshot();
        for host in buckets.iter_mut().flat_map(|b| b.hosts.iter_mut()) {
            host.name = host.ip.parse().ok().and_then(|ip| self.names.get(ip));
        }
        buckets
    }

    pub fn reset_traffic(&self) {
        self.table.read().expect("집계표 잠금이 오염되었습니다").reset();
    }

    /// 요청이 처리될 때까지 기다린다. 연결 완료까지 기다리지는 않는다.
    pub async fn connect(&self, params: ConnectParams) {
        self.request(|ack| Msg::Connect(params, ack)).await;
    }

    pub async fn disconnect(&self) {
        self.request(Msg::Disconnect).await;
    }

    /// ssh는 건드리지 않고 헬퍼의 규칙과 집계표만 새 대역 목록으로 바꾼다.
    pub async fn set_enabled(&self, cidrs: &[String]) -> Result<(), CidrError> {
        let set = cidr::validate_set(cidrs)?;
        self.request(|ack| Msg::SetEnabled(set, ack)).await;
        Ok(())
    }

    /// 연결 중이 아니면 헬퍼 연결을 놓는다. 클라이언트를 닫으면 헬퍼가 정리하고 끝난다.
    pub async fn release_helper(&self) {
        self.request(Msg::ReleaseHelper).await;
    }

    async fn request(&self, make: impl FnOnce(Ack) -> Msg) {
        let (ack, done) = oneshot::channel();
        if self.tx.send(make(ack)).is_ok() {
            let _ = done.await;
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.task.abort();
        self.pf_ticker.abort();
    }
}

struct Actor<L> {
    cfg: SessionConfig,
    launcher: L,
    log: LogFn,
    tx: mpsc::UnboundedSender<Msg>,
    state: State,
    state_tx: watch::Sender<State>,
    /// ssh 실행과 재시도 타이머를 구분한다. 중단하거나 새로 띄우면 올라가서 이전 사건이 무시된다.
    epoch: u64,
    params: Option<ConnectParams>,
    enabled: ValidatedSet,
    table: SharedTable,
    names: Arc<HostNames>,
    latency: SharedLatency,
    pf_warning: SharedPfWarning,
    /// 연결된 동안만 도는 지연 측정 작업.
    prober: Option<JoinHandle<()>>,
    helper: Option<Arc<HelperClient>>,
    proxy: Option<Proxy>,
    supervisor: Option<Supervisor>,
    exclude: Vec<Ipv4Net>,
    installed: bool,
    relay: Option<DnsRelay>,
    /// 헬퍼에 resolver 파일을 만들어 두었다. pf 규칙(`installed`)과 따로 다룬다.
    /// 헬퍼에 실제로 적용한 DNS 설정. 차단 상태에서 같은 프로필을 고쳐 재연결하면 이 값과 비교해 다시 적용한다.
    resolvers_set: Option<DnsParams>,
}

impl<L> Drop for Actor<L> {
    fn drop(&mut self) {
        if let Some(prober) = self.prober.take() {
            prober.abort();
        }
    }
}

impl<L: HelperLauncher> Actor<L> {
    fn log(&self, level: Level, message: &str) {
        (self.log)(level, SOURCE, message);
    }

    async fn run(mut self, mut rx: mpsc::UnboundedReceiver<Msg>) {
        while let Some(msg) = rx.recv().await {
            match msg {
                Msg::Connect(params, ack) => {
                    if matches!(
                        self.state,
                        State::Disconnected | State::Error { .. } | State::Blocked { .. }
                    ) {
                        self.set_table(&params.cidrs);
                        self.names.clear();
                        self.set_latency(Latency::Pending);
                        self.params = Some(params);
                        self.handle(Event::ConnectRequested).await;
                    } else {
                        self.log(Level::Warn, "이미 연결 중이라 연결 요청을 무시했습니다");
                    }
                    let _ = ack.send(());
                }
                Msg::Disconnect(ack) => {
                    self.handle(Event::DisconnectRequested).await;
                    self.names.clear();
                    let _ = ack.send(());
                }
                Msg::SetEnabled(set, ack) => {
                    self.set_enabled(set).await;
                    let _ = ack.send(());
                }
                Msg::Ssh(epoch, event) if epoch == self.epoch => {
                    let event = match event {
                        SshEvent::Ready => Event::SshReady,
                        SshEvent::Exited { code } => {
                            self.log(Level::Warn, &format!("ssh가 종료되었습니다: 종료 코드 {code:?}"));
                            Event::SshExited
                        }
                    };
                    self.handle(event).await;
                }
                Msg::Retry(epoch) if epoch == self.epoch => {
                    self.handle(Event::RetryTimerFired).await;
                }
                Msg::CheckPf => self.check_pf().await,
                Msg::ReleaseHelper(ack) => {
                    if self.state.is_active() {
                        self.log(Level::Warn, "연결 중이라 헬퍼 연결을 놓지 않았습니다");
                    } else {
                        self.drop_helper();
                    }
                    let _ = ack.send(());
                }
                Msg::Ssh(..) | Msg::Retry(_) => {}
            }
        }
    }

    fn set_table(&mut self, cidrs: &[String]) {
        match cidr::validate_set(cidrs) {
            Ok(set) => self.replace_enabled(set),
            Err(e) => {
                self.log(Level::Error, &format!("대역 목록이 올바르지 않아 모두 끕니다: {e}"));
                self.replace_enabled(empty_set());
            }
        }
    }

    fn replace_enabled(&mut self, set: ValidatedSet) {
        *self.table.write().expect("집계표 잠금이 오염되었습니다") = Arc::new(Table::new(&set.nets));
        self.enabled = set;
    }

    fn set_pf_warning(&self, value: Option<L10n>) {
        let mut slot = self.pf_warning.lock().expect("pf 경고 잠금이 오염되었습니다");
        if *slot != value {
            match &value {
                Some(message) => self.log(Level::Warn, &format!("pf 충돌: {}", message.ko)),
                None if slot.is_some() => self.log(Level::Info, "pf 충돌이 풀렸습니다"),
                None => {}
            }
            *slot = value;
        }
    }

    /// 규칙이 걸린 동안 다른 프로그램이 pf를 바꿨는지 본다. 차단 상태도 규칙이 걸려 있으니 본다.
    async fn check_pf(&mut self) {
        if !self.installed {
            self.set_pf_warning(None);
            return;
        }
        let Some(helper) = self.helper.clone() else {
            return;
        };
        match helper.check_pf().await {
            Ok(()) => self.set_pf_warning(None),
            Err(HelperError::Rejected { code: Some(code), message }) if is_pf_conflict(code) => {
                self.set_pf_warning(Some(message));
            }
            Err(HelperError::Rejected { message, .. }) => {
                self.log(Level::Warn, &format!("pf 상태를 확인하지 못했습니다: {message}"));
            }
            Err(e) => {
                self.log(Level::Error, &format!("pf 상태를 묻지 못했습니다: {e}"));
                self.drop_helper();
                self.handle(Event::HelperLost).await;
            }
        }
    }

    fn set_latency(&self, value: Latency) {
        *self.latency.lock().expect("지연 잠금이 오염되었습니다") = value;
    }

    fn set_state(&mut self, state: State) {
        let entered_connected = state == State::Connected && self.state != State::Connected;
        let left_connected = state != State::Connected && self.state == State::Connected;
        self.state = state.clone();
        self.state_tx.send_replace(state);
        if entered_connected {
            self.start_prober();
        } else if left_connected {
            self.stop_prober();
        }
    }

    /// 서버가 측정용 연결을 거부한 연결(`Unavailable`)은 재연결해도 다시 재지 않는다.
    fn start_prober(&mut self) {
        let Some(params) = &self.params else {
            return;
        };
        if self.latency() == Latency::Unavailable {
            return;
        }
        let explicit = params.ssh.port;
        let query = ssh_args::config_args(params.ssh.config_file.as_deref()).map(|mut args| {
            args.extend(["--".to_string(), params.ssh.host.clone()]);
            args
        });
        let ssh_path = self.cfg.ssh_path.clone();
        let socks_port = self.cfg.socks_port;
        let shared = self.latency.clone();
        let log = self.log.clone();
        self.prober = Some(tokio::spawn(async move {
            // 포트를 프로필에 적지 않았으면 ~/.ssh/config의 Port를 따른다. 서버 sshd가 듣는 포트여야 측정이 거부되지 않는다.
            let port = if explicit != 0 {
                explicit
            } else {
                match query {
                    Ok(args) => ssh::query_config(&ssh_path, &args)
                        .await
                        .ok()
                        .and_then(|dump| dump.port)
                        .unwrap_or(DEFAULT_SSH_PORT),
                    Err(_) => DEFAULT_SSH_PORT,
                }
            };
            let target = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
            latency::run(socks_port, target, PROBE_INTERVAL, PROBE_TIMEOUT, shared, log).await;
        }));
    }

    fn stop_prober(&mut self) {
        if let Some(prober) = self.prober.take() {
            prober.abort();
        }
        if self.latency() != Latency::Unavailable {
            self.set_latency(Latency::Pending);
        }
    }

    fn latency(&self) -> Latency {
        *self.latency.lock().expect("지연 잠금이 오염되었습니다")
    }

    async fn handle(&mut self, first: Event) {
        let mut queue = VecDeque::from([first]);
        while let Some(event) = queue.pop_front() {
            let policy = self.params.as_ref().map(|p| p.reconnect).unwrap_or_default();
            let (next, actions) = transition(self.state.clone(), event.clone(), &policy);
            let connected = event == Event::SshReady && next == State::Connected;
            self.set_state(next);
            for action in actions {
                if let Some(event) = self.run_action(action).await {
                    queue.push_back(event);
                }
            }
            if connected {
                // DNS 설정이 실패하면 Error가 되므로 규칙은 걸지 않는다.
                let event = match self.apply_resolvers().await {
                    None if self.state == State::Connected => self.apply_rules().await,
                    other => other,
                };
                if let Some(event) = event {
                    queue.push_back(event);
                }
            }
        }
    }

    async fn run_action(&mut self, action: Action) -> Option<Event> {
        match action {
            Action::StartSsh => self.start_ssh().await,
            Action::StopSsh => {
                self.stop_ssh().await;
                None
            }
            Action::FlushRules => {
                self.flush().await;
                self.clear_resolvers().await;
                None
            }
            Action::ScheduleRetry { delay_secs } => {
                let (tx, epoch) = (self.tx.clone(), self.epoch);
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_secs(delay_secs)).await;
                    let _ = tx.send(Msg::Retry(epoch));
                });
                None
            }
        }
    }

    async fn stop_ssh(&mut self) {
        self.epoch += 1;
        if let Some(supervisor) = self.supervisor.take() {
            supervisor.stop().await;
        }
    }

    async fn flush(&mut self) {
        self.installed = false;
        self.set_pf_warning(None);
        let Some(helper) = self.helper.clone() else {
            return;
        };
        if let Err(e) = helper.flush().await {
            self.log(Level::Error, &format!("규칙을 비우지 못했습니다: {e}"));
            if !matches!(e, HelperError::Rejected { .. }) {
                self.drop_helper();
            }
        }
    }

    fn drop_helper(&mut self) {
        self.helper = None;
        self.proxy = None;
        self.relay = None;
        self.installed = false;
        self.set_pf_warning(None);
        self.resolvers_set = None;
    }

    /// 릴레이를 멈추고 헬퍼의 resolver 파일을 지운다. 규칙 토글과 무관하게 연결을 끝낼 때만 부른다.
    async fn clear_resolvers(&mut self) {
        let was_set = self.resolvers_set.take().is_some();
        if was_set
            && let Some(helper) = self.helper.clone()
            && let Err(e) = helper.clear_resolvers().await
        {
            self.log(Level::Error, &format!("resolver 파일을 지우지 못했습니다: {e}"));
            if !matches!(e, HelperError::Rejected { .. }) {
                self.drop_helper();
            }
        }
        self.relay = None;
    }

    /// DNS 설정이 있으면 릴레이를 띄우고 헬퍼에 resolver 파일을 만들게 한다. 이미 만들었으면 그대로 둔다.
    async fn apply_resolvers(&mut self) -> Option<Event> {
        let Some(dns) = self.params.as_ref().and_then(|p| p.dns.clone()) else {
            // DNS를 지운 프로필로 다시 연결하면 남은 resolver를 정리한다.
            if self.resolvers_set.is_some() {
                self.clear_resolvers().await;
            }
            return None;
        };
        if self.resolvers_set.as_ref() == Some(&dns) {
            return None;
        }
        if let Err(e) = self.ensure_helper().await {
            self.fail_helper_prepare(&e).await;
            return None;
        }
        let helper = self.helper.clone()?;
        let relay = match DnsRelay::start(self.cfg.socks_port, dns.server, self.names.clone(), self.log.clone()).await {
            Ok(relay) => relay,
            Err(e) => {
                self.log(Level::Error, &format!("DNS 릴레이를 시작하지 못했습니다: {e}"));
                self.stop_ssh().await;
                self.set_state(State::Error {
                    message: L10n::new(
                        format!("DNS 릴레이를 시작하지 못했습니다: {e}"),
                        format!("Could not start the DNS relay: {e}"),
                    ),
                });
                return None;
            }
        };
        match helper.set_resolvers(&dns.domains, relay.port()).await {
            Ok(()) => {
                // 헬퍼가 파일을 새 포트로 바꾼 뒤에 이전 릴레이를 내린다. 그 사이 질의가 평소 DNS로 새지 않는다.
                self.relay = Some(relay);
                self.resolvers_set = Some(dns);
                None
            }
            Err(HelperError::Rejected { code, message }) => {
                self.log(Level::Error, &format!("헬퍼가 DNS 설정을 거부했습니다({code:?}): {message}"));
                self.stop_ssh().await;
                self.set_state(State::Error {
                    message: L10n::caused_by(
                        L10n::new("DNS를 설정하지 못했습니다", "Could not set up DNS"),
                        &message,
                    ),
                });
                None
            }
            Err(e) => {
                self.log(Level::Error, &format!("DNS 설정을 보내지 못했습니다: {e}"));
                self.drop_helper();
                Some(Event::HelperLost)
            }
        }
    }

    async fn start_ssh(&mut self) -> Option<Event> {
        let Some(params) = self.params.clone() else {
            self.log(Level::Error, "연결 정보가 없어 ssh를 시작하지 못했습니다");
            return Some(Event::SshExited);
        };
        self.exclude = self.resolve_exclude(&params).await;
        if (!self.enabled.nets.is_empty() || params.dns.is_some())
            && let Err(e) = self.ensure_helper().await
        {
            self.fail_helper_prepare(&e).await;
            return None;
        }
        if self.installed
            && let Some(event) = self.apply_rules().await
        {
            return Some(event);
        }
        let args = match ssh_args::build(&params.ssh, &params.forwards, self.cfg.socks_port) {
            Ok(args) => args,
            Err(e) => {
                self.log(Level::Error, &format!("ssh 인자를 만들지 못했습니다: {e}"));
                return Some(Event::SshExited);
            }
        };
        self.epoch += 1;
        let epoch = self.epoch;
        let tx = self.tx.clone();
        let on_event: EventFn = Arc::new(move |event| {
            let _ = tx.send(Msg::Ssh(epoch, event));
        });
        match Supervisor::spawn(&self.cfg.ssh_path, &args, self.cfg.socks_port, self.log.clone(), on_event) {
            Ok(supervisor) => {
                self.supervisor = Some(supervisor);
                None
            }
            Err(e) => {
                self.log(Level::Error, &format!("ssh를 실행하지 못했습니다: {e}"));
                Some(Event::SshExited)
            }
        }
    }

    async fn ensure_helper(&mut self) -> Result<(), L10n> {
        if self.helper.is_some() {
            return Ok(());
        }
        self.launcher.launch().await?;
        let mut attempt = 1;
        let client = loop {
            match HelperClient::connect(&self.cfg.helper_socket).await {
                Ok(client) => break Arc::new(client),
                Err(e) if attempt == HELPER_CONNECT_ATTEMPTS => {
                    return Err(L10n::new(
                        format!("헬퍼 소켓에 연결하지 못했습니다: {e}"),
                        format!("Could not connect to the helper socket: {e}"),
                    ));
                }
                Err(_) => {
                    attempt += 1;
                    tokio::time::sleep(HELPER_CONNECT_INTERVAL).await;
                }
            }
        };
        client.wait_ready().await.map_err(|e| {
            L10n::new(
                format!("헬퍼가 응답하지 않습니다. 다른 ssh-jumper가 헬퍼를 쓰고 있지 않은지 확인하세요: {e}"),
                "The helper did not answer. Check that no other ssh-jumper is using the helper.",
            )
        })?;
        let proxy = Proxy::start(
            client.clone(),
            self.table.clone(),
            self.cfg.socks_port,
            self.log.clone(),
        )
        .await
        .map_err(|e| {
            L10n::new(
                format!("프록시를 시작하지 못했습니다: {e}"),
                format!("Could not start the proxy: {e}"),
            )
        })?;
        self.helper = Some(client);
        self.proxy = Some(proxy);
        Ok(())
    }

    /// 켜진 대역이 있으면 규칙을 설치하고, 없으면 설치된 규칙을 비운다.
    async fn apply_rules(&mut self) -> Option<Event> {
        if self.enabled.nets.is_empty() {
            if self.installed {
                self.flush().await;
            }
            return None;
        }
        if let Err(e) = self.ensure_helper().await {
            self.fail_helper_prepare(&e).await;
            return None;
        }
        let helper = self.helper.clone()?;
        let port = self.proxy.as_ref()?.port();
        match helper.set_rules(&self.enabled, port, &self.exclude).await {
            Ok(()) => {
                self.installed = true;
                // 연결 전부터 다른 프로그램이 pf를 바꿔 두었으면 첫 주기를 기다리지 않고 바로 알린다.
                let _ = self.tx.send(Msg::CheckPf);
                None
            }
            Err(HelperError::Rejected { code, message }) => {
                self.log(Level::Error, &format!("헬퍼가 규칙을 거부했습니다({code:?}): {message}"));
                self.stop_ssh().await;
                self.clear_resolvers().await;
                self.set_state(State::Error {
                    message: L10n::caused_by(
                        L10n::new("규칙을 적용하지 못했습니다", "Could not apply the rules"),
                        &message,
                    ),
                });
                None
            }
            Err(e) => {
                self.log(Level::Error, &format!("규칙을 보내지 못했습니다: {e}"));
                self.drop_helper();
                Some(Event::HelperLost)
            }
        }
    }

    /// 헬퍼를 띄우거나 연결하지 못한 경우다. 재시도 없이 사유를 담아 Error로 둔다.
    async fn fail_helper_prepare(&mut self, reason: &L10n) {
        let message = L10n::caused_by(
            L10n::new("헬퍼를 준비하지 못했습니다", "Could not prepare the helper"),
            reason,
        );
        self.log(Level::Error, &message.ko);
        self.stop_ssh().await;
        self.set_state(State::Error { message });
    }

    async fn set_enabled(&mut self, set: ValidatedSet) {
        self.replace_enabled(set);
        let active = self.state.is_active();
        if (self.state == State::Connected || (active && self.installed))
            && let Some(event) = self.apply_rules().await
        {
            self.handle(event).await;
        }
    }

    /// 사용자가 뺀 대역과 첫 홉이 가리키는 마지막 호스트의 IPv4 주소(/32).
    /// 첫 홉 주소를 구하지 못하면 경고를 남기고 사용자 대역만 쓴다.
    async fn resolve_exclude(&self, params: &ConnectParams) -> Vec<Ipv4Net> {
        let mut out: Vec<Ipv4Net> = Vec::new();
        for text in &params.exclude {
            match cidr::parse(text) {
                Ok(net) if !out.contains(&net) => out.push(net),
                Ok(_) => {}
                Err(e) => self.log(Level::Warn, &format!("제외 대역을 건너뜁니다: {e}")),
            }
        }
        match self.first_hop_addrs(params).await {
            Ok(addrs) => {
                for addr in addrs {
                    let net = Ipv4Net::from(addr);
                    if !out.contains(&net) {
                        out.push(net);
                    }
                }
            }
            Err(reason) => {
                self.log(
                    Level::Warn,
                    &format!("첫 홉 주소를 구하지 못해 exclude 없이 진행합니다: {reason}"),
                );
            }
        }
        out.truncate(MAX_EXCLUDE);
        out
    }

    async fn first_hop_addrs(&self, params: &ConnectParams) -> Result<Vec<Ipv4Addr>, String> {
        let ssh_path = self.cfg.ssh_path.as_path();
        let config = ssh_args::config_args(params.ssh.config_file.as_deref()).map_err(|e| e.to_string())?;
        let mut args = config.clone();
        if !params.ssh.jump.is_empty() {
            args.push("-J".to_string());
            args.push(params.ssh.jump.join(","));
        }
        args.push("--".to_string());
        args.push(params.ssh.host.clone());
        let dump = ssh::query_config(ssh_path, &args).await.map_err(|e| e.ko)?;
        let FirstHop::Host(mut hop) = ssh_args::first_hop(&params.ssh.jump, &dump) else {
            return Err("ProxyCommand를 쓰는 연결입니다".into());
        };
        for _ in 0..MAX_HOP_DEPTH {
            let host = hop_host(&hop).to_string();
            let mut hop_args = config.clone();
            hop_args.extend(["--".to_string(), host.clone()]);
            let dump = ssh::query_config(ssh_path, &hop_args).await.map_err(|e| e.ko)?;
            if dump
                .proxycommand
                .as_deref()
                .is_some_and(|c| !c.eq_ignore_ascii_case("none"))
            {
                return Err(format!("{host}가 ProxyCommand를 씁니다"));
            }
            let next = dump
                .proxyjump
                .as_deref()
                .filter(|p| !p.eq_ignore_ascii_case("none"))
                .and_then(|p| p.split(',').next())
                .map(str::trim)
                .filter(|p| !p.is_empty());
            if let Some(next) = next {
                hop = next.to_string();
                continue;
            }
            let final_host = dump.hostname.unwrap_or(host);
            return resolve_v4(&final_host).await;
        }
        Err(format!("ProxyJump가 {MAX_HOP_DEPTH}단계를 넘습니다"))
    }
}

/// `[user@]host[:port]`에서 host만 남긴다.
fn hop_host(hop: &str) -> &str {
    let hop = hop.rsplit_once('@').map_or(hop, |(_, rest)| rest);
    match hop.rsplit_once(':') {
        Some((host, port))
            if !host.contains(':') && !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) =>
        {
            host
        }
        _ => hop,
    }
}

async fn resolve_v4(host: &str) -> Result<Vec<Ipv4Addr>, String> {
    let addrs = tokio::net::lookup_host((host, 0))
        .await
        .map_err(|e| format!("{host}를 풀지 못했습니다: {e}"))?;
    let mut out: Vec<Ipv4Addr> = Vec::new();
    for addr in addrs {
        if let std::net::SocketAddr::V4(v4) = addr
            && !out.contains(v4.ip())
        {
            out.push(*v4.ip());
        }
    }
    if out.is_empty() {
        return Err(format!("{host}의 IPv4 주소가 없습니다"));
    }
    out.truncate(MAX_EXCLUDE);
    Ok(out)
}
