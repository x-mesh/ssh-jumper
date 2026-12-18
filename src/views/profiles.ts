import {
  deleteProfile,
  errorText,
  listProfiles,
  listIdentityFiles,
  listSshHosts,
  resolveSshHost,
  saveProfile,
  setAllEnabled,
  setCidrEnabled,
  suggestRoutes,
  type ForwardKind,
  type RouteCandidate,
  type Profile,
  type Status,
} from "../api";
import { MAX_DNS_DOMAINS, checkCidrs, dnsDomainError, dnsServerError, esc, icon, parseCidr, portError } from "../format";
import { t } from "../i18n";
import type { View } from "./status";

interface DraftForward {
  kind: ForwardKind;
  bind: string;
  listen: string;
  destHost: string;
  destPort: string;
}

interface Draft {
  id: string;
  name: string;
  host: string;
  user: string;
  port: string;
  identity: string;
  configFile: string;
  jump: string[];
  cidrs: { cidr: string; enabled: boolean }[];
  exclude: string[];
  dnsServer: string;
  dnsDomains: string[];
  forwards: DraftForward[];
}

interface Message {
  kind: "error" | "warn";
  text: string;
}

const FORWARD_KINDS: ForwardKind[] = ["local", "remote", "dynamic"];

function toDraft(p: Profile): Draft {
  return {
    id: p.id,
    name: p.name,
    host: p.ssh.host,
    user: p.ssh.user,
    port: String(p.ssh.port),
    identity: p.ssh.identity_file ?? "",
    configFile: p.ssh.config_file ?? DEFAULT_SSH_CONFIG,
    jump: [...p.ssh.jump],
    cidrs: p.cidrs.map((c) => ({ ...c })),
    exclude: [...(p.exclude ?? [])],
    dnsServer: p.dns?.server ?? "",
    dnsDomains: [...(p.dns?.domains ?? [])],
    forwards: p.forwards.map((f) => ({
      kind: f.kind,
      bind: f.bind_addr,
      listen: String(f.listen_port),
      destHost: f.dest_host ?? "",
      destPort: f.dest_port === null ? "" : String(f.dest_port),
    })),
  };
}

const DEFAULT_SSH_CONFIG = "~/.ssh/config";

/** 기본 경로는 null로 보낸다. 백엔드가 이때 ssh에 -F를 붙이지 않는다. */
function configArg(value: string): string | null {
  const v = value.trim();
  return v === "" || v === DEFAULT_SSH_CONFIG ? null : v;
}

function newDraft(): Draft {
  return {
    id: crypto.randomUUID(),
    name: "",
    host: "",
    user: "",
    port: "22",
    identity: "",
    configFile: DEFAULT_SSH_CONFIG,
    jump: [],
    cidrs: [],
    exclude: [],
    dnsServer: "",
    dnsDomains: [],
    forwards: [],
  };
}

function parsePort(text: string): number | null {
  return text.trim() === "" ? null : Number(text.trim());
}

function toProfile(d: Draft): Profile {
  const domains = d.dnsDomains.map((x) => x.trim()).filter((x) => x !== "");
  return {
    id: d.id,
    name: d.name.trim(),
    ssh: {
      host: d.host.trim(),
      user: d.user.trim(),
      port: parsePort(d.port) ?? 0,
      identity_file: d.identity.trim() === "" ? null : d.identity.trim(),
      config_file: configArg(d.configFile),
      jump: d.jump.map((j) => j.trim()).filter((j) => j !== ""),
    },
    cidrs: d.cidrs.map((c) => ({ cidr: c.cidr.trim(), enabled: c.enabled })),
    exclude: d.exclude.map((c) => c.trim()).filter((c) => c !== ""),
    dns: domains.length ? { server: d.dnsServer.trim(), domains } : null,
    forwards: d.forwards.map((f) => ({
      kind: f.kind,
      bind_addr: f.bind.trim(),
      listen_port: parsePort(f.listen) ?? 0,
      dest_host: f.kind === "dynamic" ? null : f.destHost.trim(),
      dest_port: f.kind === "dynamic" ? null : parsePort(f.destPort),
    })),
  };
}

/** 입력과 오류 문구. applyMessages는 오류 문구 바로 앞 형제를 입력으로 본다. */
function cell(control: string, key: string): string {
  return `<div class="sj-cell">${control}<p class="jk-error" data-msg="${key}" hidden></p></div>`;
}

function tip(label: string, text: string): string {
  return `<span class="jk-tip"><button type="button" class="jk-help" aria-label="${esc(t("profiles.helpAria", { label }))}">${icon("help")}</button><span role="tooltip">${text}</span></span>`;
}

function row(label: string, id: string, body: string, help = ""): string {
  return `<div class="sj-row"><span class="sj-row-label"><label for="${id}">${label}</label>${help ? tip(label, help) : ""}</span>${body}</div>`;
}

function input(id: string, data: string, value: string, extra = "", cls = ""): string {
  return `<input class="jk-input sj-in ${cls}" id="${id}" ${data} value="${esc(value)}" ${extra}>`;
}

function srInput(label: string, id: string, data: string, value: string, extra = "", cls = ""): string {
  return `<label class="jk-sr" for="${id}">${label}</label>${input(id, data, value, extra, cls)}`;
}

export interface ProfilesOptions {
  /** 목록을 읽은 뒤 새 프로필을 연다. 값은 미리 채울 ssh 별칭이고, 빈 문자열이면 별칭 없이 연다. */
  newHost?: string;
  /** 저장한 새 프로필로 연결하러 간다. */
  onSaveAndConnect: (profileId: string) => void;
}

/** 대역이나 DNS를 쓰면 헬퍼가 관리자 권한으로 떠야 해서 연결할 때 암호를 묻는다. */
function needsAdmin(d: Draft): boolean {
  return d.cidrs.some((c) => c.enabled) || d.dnsDomains.some((x) => x.trim() !== "");
}

function carriesNothing(d: Draft): boolean {
  return d.forwards.length === 0 && !d.cidrs.some((c) => c.enabled);
}

export function mountProfiles(
  root: HTMLElement,
  getStatus: () => Status | null,
  onChanged: () => void,
  options: ProfilesOptions,
): View {
  root.innerHTML = `
    <div class="sj-view">
      <div class="sj-view-head">
        <h2>${t("profiles.title")}</h2>
        <label class="jk-sr" for="pf-pick">${t("profiles.pick")}</label>
        <select class="jk-select jk-select-s sj-pick" id="pf-pick"></select>
        <button type="button" class="jk-btn" id="pf-add">${icon("plus")} ${t("profiles.add")}</button>
      </div>
      <div id="pf-load-error"></div>
      <div id="pf-editor" style="display:grid;grid-template-rows:minmax(0,1fr);min-height:0"></div>
      <datalist id="pf-hosts"></datalist>
      <datalist id="pf-keys"></datalist>
    </div>`;

  const list = root.querySelector<HTMLSelectElement>("#pf-pick")!;
  const editor = root.querySelector<HTMLElement>("#pf-editor")!;
  const loadError = root.querySelector<HTMLElement>("#pf-load-error")!;
  const hostList = root.querySelector<HTMLElement>("#pf-hosts")!;
  const keyList = root.querySelector<HTMLElement>("#pf-keys")!;

  let profiles: Profile[] = [];
  let draft: Draft | null = null;
  let savedCidrs = new Set<string>();
  let isNew = false;
  let submitted = false;
  let saveError = "";
  let saveOk = false;
  let confirmDelete = false;
  let confirmEmptyConnect = false;
  let knownHosts = new Set<string>();
  let hostHint = "";
  type RouteFind =
    | { kind: "idle" }
    | { kind: "loading" }
    | { kind: "error"; text: string }
    | { kind: "done"; items: RouteCandidate[] };
  let routeFind: RouteFind = { kind: "idle" };
  let routeSeq = 0;

  const showLoadError = (text: string) => {
    loadError.innerHTML = text
      ? `<div class="jk-callout jk-callout-error" role="alert" style="margin:var(--jk-space-3) var(--jk-space-5) 0"><span class="jk-callout-badge">${icon("alert")}</span><b>${esc(text)}</b></div>`
      : "";
  };

  const messages = (): Map<string, Message> => {
    const out = new Map<string, Message>();
    if (!draft) return out;
    const err = (key: string, text: string | null) => {
      if (text) out.set(key, { kind: "error", text });
    };
    if (submitted) {
      err("name", draft.name.trim() === "" ? t("profiles.nameRequired") : null);
      err("host", draft.host.trim() === "" ? t("profiles.hostRequired") : null);
      err("port", portError(parsePort(draft.port)));
      draft.forwards.forEach((f, i) => {
        err(`fwd.${i}.listen`, portError(parsePort(f.listen)));
        if (f.kind !== "dynamic") {
          err(`fwd.${i}.destHost`, f.destHost.trim() === "" ? t("profiles.destHostRequired") : null);
          err(`fwd.${i}.destPort`, portError(parsePort(f.destPort)));
        }
        err(`fwd.${i}.bind`, f.bind.trim() === "" ? t("profiles.bindRequired") : null);
      });
    }
    const check = checkCidrs(draft.cidrs.map((c) => c.cidr));
    draft.cidrs.forEach((c, i) => {
      const e = check.errors[i];
      if (e && (submitted || c.cidr.trim() !== "")) err(`cidr.${i}`, e);
      else if (check.warnings[i]) out.set(`cidr.${i}`, { kind: "warn", text: check.warnings[i]! });
    });
    const ranges = draft.cidrs.map((c) => parseCidr(c.cidr)).filter((r) => typeof r !== "string");
    const seenExclude = new Set<string>();
    draft.exclude.forEach((text, i) => {
      if (text.trim() === "") return;
      const r = parseCidr(text);
      if (typeof r === "string") return err(`exclude.${i}`, r);
      if (seenExclude.has(r.key)) return err(`exclude.${i}`, t("profiles.excludeDuplicate"));
      seenExclude.add(r.key);
      if (!ranges.some((c) => c.start <= r.start && r.end <= c.end)) {
        out.set(`exclude.${i}`, { kind: "warn", text: t("profiles.excludeOutside") });
      }
    });
    const seenDomain = new Set<string>();
    let domainCount = 0;
    draft.dnsDomains.forEach((text, i) => {
      if (text.trim() === "") return;
      domainCount += 1;
      const e = dnsDomainError(text);
      if (e) return err(`dnsDomain.${i}`, e);
      const key = text.trim().toLowerCase();
      if (seenDomain.has(key)) return err(`dnsDomain.${i}`, t("dns.duplicate"));
      seenDomain.add(key);
      if (domainCount > MAX_DNS_DOMAINS) err(`dnsDomain.${i}`, t("dns.tooMany", { max: MAX_DNS_DOMAINS }));
    });
    if (domainCount > 0) {
      if (draft.dnsServer.trim() !== "") err("dnsServer", dnsServerError(draft.dnsServer));
      else if (submitted) err("dnsServer", t("dns.serverRequired"));
    }
    return out;
  };

  const applyMessages = () => {
    const all = messages();
    editor.querySelectorAll<HTMLElement>("[data-msg]").forEach((el) => {
      const m = all.get(el.dataset.msg!);
      el.hidden = !m;
      el.className = m?.kind === "warn" ? "jk-hint" : "jk-error";
      el.innerHTML = m ? `${icon("info", "jk-i-s")} ${esc(m.text)}` : "";
      const control = el.previousElementSibling?.matches("input,select") ? el.previousElementSibling : null;
      if (control && m?.kind === "error") control.setAttribute("aria-invalid", "true");
      else control?.removeAttribute("aria-invalid");
    });
  };

  const renderList = () => {
    const status = getStatus();
    const options = profiles.map((p) => {
      const active = status && status.profile_id === p.id && status.state !== "disconnected";
      const label = active
        ? t("profiles.optionActive", { name: p.name || t("profiles.unnamed") })
        : p.name || t("profiles.unnamed");
      return `<option value="${esc(p.id)}" ${draft?.id === p.id && !isNew ? "selected" : ""}>${esc(label)}</option>`;
    });
    if (isNew) options.push(`<option value="" selected>${t("profiles.new")}</option>`);
    else if (profiles.length === 0) options.push(`<option value="" selected>${t("profiles.none")}</option>`);
    list.innerHTML = options.join("");
    list.disabled = profiles.length === 0 && !isNew;
  };

  const renderEditor = () => {
    if (!draft) {
      editor.innerHTML = `<div class="sj-view-body"><div class="jk-empty"><p>${t("profiles.empty")}</p></div></div>`;
      return;
    }
    const d = draft;
    const del = (act: string, i: number, label: string) =>
      `<button type="button" class="jk-btn jk-btn-icon" data-act="${act}" data-i="${i}" aria-label="${esc(t("profiles.deleteAria", { label }))}">${icon("close")}</button>`;
    const cidrRows = d.cidrs
      .map(
        (c, i) => `
      <div class="sj-li">
        ${cell(srInput(t("profiles.cidrN", { n: i + 1 }), `pf-cidr-${i}`, `data-k="cidr" data-i="${i}"`, c.cidr, 'placeholder="10.0.0.0/8"', "sj-mono"), `cidr.${i}`)}
        <span class="sj-sw"><label class="jk-switch"><input type="checkbox" role="switch" data-k="cidr-enabled" data-i="${i}" ${c.enabled ? "checked" : ""}> ${c.enabled ? t("common.on") : t("common.off")}</label></span>
        ${del("del-cidr", i, t("profiles.cidrN", { n: i + 1 }))}
      </div>`,
      )
      .join("");
    const excludeRows = d.exclude
      .map(
        (c, i) => `
      <div class="sj-li sj-li-2">
        ${cell(srInput(t("profiles.excludeN", { n: i + 1 }), `pf-exclude-${i}`, `data-k="exclude" data-i="${i}"`, c, 'placeholder="10.0.5.0/24"', "sj-mono"), `exclude.${i}`)}
        ${del("del-exclude", i, t("profiles.excludeN", { n: i + 1 }))}
      </div>`,
      )
      .join("");
    const dnsRows = d.dnsDomains
      .map(
        (c, i) => `
      <div class="sj-li sj-li-2">
        ${cell(srInput(t("profiles.dnsDomainN", { n: i + 1 }), `pf-dns-${i}`, `data-k="dns-domain" data-i="${i}"`, c, 'placeholder="corp.example.com" autocomplete="off"', "sj-mono"), `dnsDomain.${i}`)}
        ${del("del-dns", i, t("profiles.dnsDomainN", { n: i + 1 }))}
      </div>`,
      )
      .join("");
    const jumpRows = d.jump
      .map(
        (j, i) => `
      <div class="sj-li sj-li-2">
        ${srInput(t("profiles.jumpN", { n: i + 1 }), `pf-jump-${i}`, `data-k="jump" data-i="${i}" list="pf-hosts"`, j, 'autocomplete="off"')}
        ${del("del-jump", i, t("profiles.jumpN", { n: i + 1 }))}
      </div>`,
      )
      .join("");
    const fwdRows = d.forwards
      .map((f, i) => {
        const dyn = f.kind === "dynamic";
        return `
      <div class="sj-fw">
        <div class="sj-cell"><label class="jk-sr" for="pf-fk-${i}">${t("profiles.fwdKindAria", { n: i + 1 })}</label>
          <select class="jk-select sj-in" id="pf-fk-${i}" data-k="fwd-kind" data-i="${i}">
            ${FORWARD_KINDS.map((k) => `<option value="${k}" ${f.kind === k ? "selected" : ""}>${t(`profiles.fwdKind.${k}`)}</option>`).join("")}
          </select></div>
        ${cell(srInput(t("profiles.fwdBindAria", { n: i + 1 }), `pf-fb-${i}`, `data-k="fwd-bind" data-i="${i}"`, f.bind, "", "sj-mono"), `fwd.${i}.bind`)}
        ${cell(srInput(t("profiles.fwdListenAria", { n: i + 1 }), `pf-fl-${i}`, `data-k="fwd-listen" data-i="${i}" inputmode="numeric"`, f.listen, "", "sj-mono"), `fwd.${i}.listen`)}
        ${
          dyn
            ? `<span class="sj-fw-none jk-hint">${t("profiles.noDest")}</span><span></span>`
            : `${cell(srInput(t("profiles.fwdDestHostAria", { n: i + 1 }), `pf-fh-${i}`, `data-k="fwd-destHost" data-i="${i}"`, f.destHost, "", "sj-mono"), `fwd.${i}.destHost`)}
        ${cell(srInput(t("profiles.fwdDestPortAria", { n: i + 1 }), `pf-fp-${i}`, `data-k="fwd-destPort" data-i="${i}" inputmode="numeric"`, f.destPort, "", "sj-mono"), `fwd.${i}.destPort`)}`
        }
        ${del("del-fwd", i, t("profiles.forwardN", { n: i + 1 }))}
      </div>`;
      })
      .join("");
    const fwdHead = d.forwards.length
      ? `<div class="sj-fw sj-fw-head" aria-hidden="true"><span>${t("profiles.fwdColKind")}</span><span>${t("profiles.fwdColBind")}</span><span>${t("profiles.fwdColListen")}</span><span>${t("profiles.fwdColDestHost")}</span><span>${t("profiles.fwdColDestPort")}</span><span></span></div>`
      : "";
    const enabledCount = d.cidrs.filter((c) => c.enabled).length;
    const offerConnect = canSaveAndConnect();
    const footMessage = saveError
      ? `<p class="jk-error" role="alert">${icon("info", "jk-i-s")} ${esc(saveError)}</p>`
      : confirmEmptyConnect
        ? `<p class="jk-hint" role="alert">${icon("info", "jk-i-s")} ${t("profiles.connectNothing")}</p>`
        : saveOk
          ? `<p class="jk-hint" role="status">${t("profiles.saved")}</p>`
          : offerConnect && needsAdmin(d)
            ? `<p class="jk-hint">${t("profiles.connectNeedsAdmin")}</p>`
            : "";
    // Enter는 폼의 첫 submit 버튼을 누르므로, 관리자 암호 창까지 가는 '저장하고 연결'은 뒤에 둔다.
    const submitButtons = offerConnect
      ? `<button type="submit" class="jk-btn">${icon("check")} ${t("profiles.save")}</button>
          <button type="submit" class="jk-btn jk-btn-primary" name="then" value="connect">${icon("link")} ${t("profiles.saveConnect")}</button>`
      : `<button type="submit" class="jk-btn jk-btn-primary">${icon("check")} ${t("profiles.save")}</button>`;

    editor.innerHTML = `
      <form id="pf-form" style="display:grid;grid-template-rows:minmax(0,1fr) auto;min-height:0" novalidate>
        <div class="sj-view-body">
          <section class="sj-sec">
            <div class="sj-sec-head"><h3>${t("profiles.sshSection")}</h3>${hostHint ? `<span class="jk-hint" role="status">${esc(hostHint)}</span>` : ""}</div>
            <div class="sj-group">
              ${row(t("profiles.rowName"), "pf-name", cell(input("pf-name", 'data-k="name"', d.name), "name"))}
              ${row(t("profiles.rowConfig"), "pf-config", cell(input("pf-config", 'data-k="configFile"', d.configFile, 'autocomplete="off"', "sj-mono"), "configFile"), t("profiles.rowConfigHelp"))}
              ${row(t("profiles.rowHost"), "pf-host", cell(input("pf-host", 'data-k="host" list="pf-hosts"', d.host, 'autocomplete="off"'), "host"), t("profiles.rowHostHelp"))}
              ${row(
                t("profiles.rowUser"),
                "pf-user",
                `<div class="sj-pair">${cell(input("pf-user", 'data-k="user"', d.user), "user")}<label for="pf-port">${t("profiles.rowPort")}</label>${cell(input("pf-port", 'data-k="port" inputmode="numeric"', d.port, "", "sj-mono"), "port")}</div>`,
              )}
              ${row(t("profiles.rowIdentity"), "pf-identity", cell(input("pf-identity", 'data-k="identity" list="pf-keys"', d.identity, 'autocomplete="off"', "sj-mono"), "identity"))}
              ${row(
                t("profiles.rowJump"),
                d.jump.length ? "pf-jump-0" : "pf-add-jump",
                `<div class="sj-cell" style="gap:var(--jk-space-1-5)">${jumpRows}<div><button type="button" class="jk-btn jk-btn-soft" id="pf-add-jump" data-act="add-jump">${icon("plus")} ${t("profiles.add")}</button></div></div>`,
                t("profiles.rowJumpHelp"),
              )}
            </div>
          </section>
          <section class="sj-sec">
            <div class="sj-sec-head"><h3>${t("profiles.cidrHeading", { on: enabledCount, total: d.cidrs.length })}</h3>
              <div class="sj-sec-tools"><button type="button" class="jk-btn" data-act="find-routes" ${routeFind.kind === "loading" ? "disabled" : ""}>${icon("search")} ${t("profiles.findRoutes")}</button><button type="button" class="jk-btn" data-act="all-on">${t("profiles.allOn")}</button><button type="button" class="jk-btn" data-act="all-off">${t("profiles.allOff")}</button></div></div>
            <div class="sj-group sj-group-pad">
              ${cidrRows}
              <p class="jk-error" id="pf-cidr-error" hidden></p>
              ${routePanel()}
              <div><button type="button" class="jk-btn jk-btn-soft" data-act="add-cidr">${icon("plus")} ${t("profiles.addCidr")}</button></div>
            </div>
          </section>
          <section class="sj-sec">
            <div class="sj-sec-head"><h3>${t("profiles.excludeHeading", { n: d.exclude.length })}</h3><span class="jk-hint">${t("profiles.excludeHelp")}</span></div>
            <div class="sj-group sj-group-pad">
              ${excludeRows}
              <div><button type="button" class="jk-btn jk-btn-soft" data-act="add-exclude">${icon("plus")} ${t("profiles.addExclude")}</button></div>
            </div>
          </section>
          <section class="sj-sec">
            <div class="sj-sec-head"><h3>${t("profiles.dnsHeading", { n: d.dnsDomains.length })}</h3><span class="jk-hint">${t("profiles.dnsHelp")}</span></div>
            <div class="sj-group">
              ${row(t("profiles.rowDnsServer"), "pf-dns-server", cell(input("pf-dns-server", 'data-k="dns-server"', d.dnsServer, 'placeholder="10.0.0.2" autocomplete="off"', "sj-mono"), "dnsServer"))}
              ${row(
                t("profiles.rowDnsDomains"),
                d.dnsDomains.length ? "pf-dns-0" : "pf-add-dns",
                `<div class="sj-cell" style="gap:var(--jk-space-1-5)">${dnsRows}<div><button type="button" class="jk-btn jk-btn-soft" id="pf-add-dns" data-act="add-dns">${icon("plus")} ${t("profiles.addDnsDomain")}</button></div></div>`,
              )}
            </div>
          </section>
          <section class="sj-sec">
            <div class="sj-sec-head"><h3>${t("profiles.fwdHeading", { n: d.forwards.length })}</h3></div>
            <div class="sj-group sj-group-pad">
              ${fwdHead}${fwdRows}
              <div><button type="button" class="jk-btn jk-btn-soft" data-act="add-fwd">${icon("plus")} ${t("profiles.addForward")}</button></div>
            </div>
          </section>
        </div>
        <div class="sj-view-foot">
          ${isNew ? "" : `<button type="button" class="jk-btn jk-btn-danger-soft" data-act="delete">${icon("close")} ${confirmDelete ? t("profiles.deleteConfirm") : t("profiles.delete")}</button>`}
          <div class="sj-grow">${footMessage}</div>
          ${submitButtons}
        </div>
      </form>`;
    applyMessages();
  };

  /** 연결 중에 누르면 백엔드가 지금 연결을 끊고 넘어가므로, 연결이 없을 때 새 프로필에만 준다. */
  function canSaveAndConnect(): boolean {
    return isNew && getStatus()?.state === "disconnected";
  }

  function routePanel(): string {
    if (!draft) return "";
    switch (routeFind.kind) {
      case "idle":
        return "";
      case "loading":
        return `<p class="jk-hint" role="status">${t("profiles.routesLoading")}</p>`;
      case "error":
        return `<p class="jk-error" role="alert">${icon("alert", "jk-i-s")} ${esc(routeFind.text)}</p>`;
      case "done": {
        const close = `<button type="button" class="jk-btn" data-act="routes-close">${t("profiles.routesClose")}</button>`;
        if (!routeFind.items.length) {
          return `<div class="sj-suggest"><div class="sj-suggest-head"><span class="jk-hint">${t("profiles.routesEmpty")}</span>${close}</div></div>`;
        }
        const have = new Set(draft.cidrs.map((c) => c.cidr.trim()));
        const rows = routeFind.items
          .map((r, i) => {
            const dev = r.dev ?? "?";
            const meta = r.via ? t("profiles.routeVia", { dev, via: r.via }) : t("profiles.routeDirect", { dev });
            const action = have.has(r.cidr)
              ? `<span class="jk-tag">${t("profiles.routeAdded")}</span>`
              : `<button type="button" class="jk-btn jk-btn-soft" data-act="route-add" data-i="${i}">${icon("plus")} ${t("profiles.routeAdd")}</button>`;
            return `<div class="sj-suggest-row"><span class="sj-mono">${esc(r.cidr)}</span><span class="jk-hint">${esc(meta)}</span>${action}</div>`;
          })
          .join("");
        return `<div class="sj-suggest"><div class="sj-suggest-head"><b>${t("profiles.routesTitle")}</b><span class="jk-hint">${t("profiles.routesHelp")}</span>${close}</div>${rows}</div>`;
      }
    }
  }

  const findRoutes = async () => {
    if (!draft) return;
    if (draft.host.trim() === "") {
      routeFind = { kind: "error", text: t("profiles.findRoutesNeedHost") };
      renderEditor();
      return;
    }
    const seq = ++routeSeq;
    routeFind = { kind: "loading" };
    renderEditor();
    try {
      const items = await suggestRoutes(toProfile(draft).ssh);
      if (seq !== routeSeq) return;
      routeFind = { kind: "done", items };
    } catch (e) {
      if (seq !== routeSeq) return;
      routeFind = { kind: "error", text: t("profiles.routesFailed", { error: errorText(e) }) };
    }
    renderEditor();
  };

  const renderAll = () => {
    renderList();
    renderEditor();
  };

  const select = (p: Profile | null) => {
    draft = p ? toDraft(p) : null;
    hostHint = "";
    routeFind = { kind: "idle" };
    routeSeq++;
    savedCidrs = new Set(p ? p.cidrs.map((c) => c.cidr) : []);
    isNew = false;
    submitted = false;
    saveError = "";
    saveOk = false;
    confirmDelete = false;
    confirmEmptyConnect = false;
    if (draft) loadHosts(configArg(draft.configFile));
    renderAll();
  };

  const reload = async (pickId?: string) => {
    try {
      profiles = await listProfiles();
      showLoadError("");
    } catch (e) {
      showLoadError(t("profiles.loadFailed", { error: errorText(e) }));
      return;
    }
    const target = profiles.find((p) => p.id === (pickId ?? draft?.id)) ?? profiles[0] ?? null;
    select(target);
  };

  let hostsLoadedFor: string | null | undefined;
  const loadHosts = (configFile: string | null) => {
    if (configFile === hostsLoadedFor) return;
    hostsLoadedFor = configFile;
    void listSshHosts(configFile)
      .then((hosts) => {
        // 응답 전에 다른 설정 파일을 요청했으면 늦게 온 목록은 버린다.
        if (hostsLoadedFor !== configFile) return;
        knownHosts = new Set(hosts);
        hostList.innerHTML = hosts.map((h) => `<option value="${esc(h)}"></option>`).join("");
      })
      .catch((e) => showLoadError(t("profiles.hostsFailed", { error: errorText(e) })));
  };
  loadHosts(null);
  void listIdentityFiles()
    .then((keys) => {
      keyList.innerHTML = keys.map((k) => `<option value="${esc(k)}"></option>`).join("");
    })
    .catch((e) => showLoadError(t("profiles.keysFailed", { error: errorText(e) })));
  void reload().then(() => {
    if (options.newHost !== undefined) startNew(options.newHost);
  });

  const fillFromConfig = (alias: string) => {
    const target = draft;
    void resolveSshHost(alias, configArg(target?.configFile ?? ""))
      .then((h) => {
        // 응답을 기다리는 동안 다른 프로필로 옮겼거나 호스트를 바꿨으면 버린다.
        if (draft !== target || !target || target.host.trim() !== alias) return;
        // 별칭을 고르면 그 설정으로 덮어쓰고, 새 프로필의 ssh 기본값은 비어 있는 칸에만 넣는다.
        const overwrite = alias !== "";
        if (overwrite || target.user === "") target.user = h.user;
        if (overwrite || target.port === "" || target.port === "22") target.port = String(h.port);
        if (overwrite || target.identity === "") target.identity = h.identity_file ?? "";
        if (overwrite || target.jump.length === 0) target.jump = [...h.jump];
        if (alias !== "") hostHint = t("profiles.hostFilled", { alias });
        renderEditor();
      })
      .catch((e) => {
        if (draft !== target) return;
        hostHint = t("profiles.hostFillFailed", { error: errorText(e) });
        renderEditor();
      });
  };

  editor.addEventListener("change", (ev) => {
    const el = ev.target as HTMLInputElement;
    const alias = el.value.trim();
    if (el.dataset.k === "host" && draft && knownHosts.has(alias)) fillFromConfig(alias);
    if (el.dataset.k === "configFile" && draft) loadHosts(configArg(draft.configFile));
  });

  function startNew(host: string): void {
    select(null);
    draft = newDraft();
    isNew = true;
    // fillFromConfig는 응답이 왔을 때 draft.host가 별칭과 같아야 반영한다.
    draft.host = host;
    draft.name = host;
    renderAll();
    editor.querySelector<HTMLInputElement>("#pf-name")?.focus();
    fillFromConfig(host);
  }

  root.querySelector("#pf-add")!.addEventListener("click", () => startNew(""));

  list.addEventListener("change", () => {
    const picked = profiles.find((p) => p.id === list.value);
    if (picked) select(picked);
  });

  editor.addEventListener("input", (ev) => {
    const el = ev.target as HTMLInputElement | HTMLSelectElement;
    const k = el.dataset.k;
    if (!draft || !k) return;
    const i = Number(el.dataset.i);
    saveOk = false;
    confirmEmptyConnect = false;
    switch (k) {
      case "name": case "host": case "user": case "port": case "identity": case "configFile":
        draft[k] = el.value;
        break;
      case "jump": draft.jump[i] = el.value; break;
      case "cidr": draft.cidrs[i].cidr = el.value; break;
      case "exclude": draft.exclude[i] = el.value; break;
      case "dns-server": draft.dnsServer = el.value; break;
      case "dns-domain": draft.dnsDomains[i] = el.value; break;
      case "fwd-bind": draft.forwards[i].bind = el.value; break;
      case "fwd-listen": draft.forwards[i].listen = el.value; break;
      case "fwd-destHost": draft.forwards[i].destHost = el.value; break;
      case "fwd-destPort": draft.forwards[i].destPort = el.value; break;
      case "fwd-kind":
        draft.forwards[i].kind = el.value as ForwardKind;
        renderEditor();
        return;
      case "cidr-enabled":
        void toggleCidr(i, (el as HTMLInputElement).checked);
        return;
    }
    applyMessages();
  });

  const showCidrError = (text: string) => {
    const el = editor.querySelector<HTMLElement>("#pf-cidr-error");
    if (!el) return;
    el.hidden = text === "";
    el.innerHTML = text ? `${icon("info", "jk-i-s")} ${esc(text)}` : "";
  };

  const toggleCidr = async (i: number, enabled: boolean) => {
    if (!draft) return;
    const entry = draft.cidrs[i];
    const previous = entry.enabled;
    entry.enabled = enabled;
    if (!isNew && savedCidrs.has(entry.cidr.trim())) {
      try {
        await setCidrEnabled(draft.id, entry.cidr.trim(), enabled);
        showCidrError("");
        onChanged();
      } catch (e) {
        entry.enabled = previous;
        renderEditor();
        showCidrError(t(enabled ? "profiles.cidrOnFailed" : "profiles.cidrOffFailed", { cidr: entry.cidr, error: errorText(e) }));
        return;
      }
    }
    renderEditor();
  };

  const setAll = async (enabled: boolean) => {
    if (!draft) return;
    const before = draft.cidrs.map((c) => c.enabled);
    draft.cidrs.forEach((c) => (c.enabled = enabled));
    if (!isNew && savedCidrs.size > 0) {
      try {
        await setAllEnabled(draft.id, enabled);
        onChanged();
      } catch (e) {
        draft.cidrs.forEach((c, i) => (c.enabled = before[i]));
        renderEditor();
        showCidrError(t(enabled ? "profiles.allOnFailed" : "profiles.allOffFailed", { error: errorText(e) }));
        return;
      }
    }
    renderEditor();
  };

  editor.addEventListener("click", (ev) => {
    const btn = (ev.target as HTMLElement).closest<HTMLElement>("[data-act]");
    if (!btn || !draft) return;
    const i = Number(btn.dataset.i);
    const act = btn.dataset.act;
    if (act !== "delete") confirmDelete = false;
    saveOk = false;
    confirmEmptyConnect = false;
    switch (act) {
      case "add-jump": draft.jump.push(""); renderEditor(); editor.querySelector<HTMLInputElement>(`#pf-jump-${draft.jump.length - 1}`)?.focus(); return;
      case "del-jump": draft.jump.splice(i, 1); break;
      case "add-cidr": draft.cidrs.push({ cidr: "", enabled: true }); renderEditor(); editor.querySelector<HTMLInputElement>(`#pf-cidr-${draft.cidrs.length - 1}`)?.focus(); return;
      case "del-cidr": draft.cidrs.splice(i, 1); break;
      case "add-exclude": draft.exclude.push(""); renderEditor(); editor.querySelector<HTMLInputElement>(`#pf-exclude-${draft.exclude.length - 1}`)?.focus(); return;
      case "del-exclude": draft.exclude.splice(i, 1); break;
      case "add-dns": draft.dnsDomains.push(""); renderEditor(); editor.querySelector<HTMLInputElement>(`#pf-dns-${draft.dnsDomains.length - 1}`)?.focus(); return;
      case "del-dns": draft.dnsDomains.splice(i, 1); break;
      case "add-fwd":
        draft.forwards.push({ kind: "local", bind: "127.0.0.1", listen: "", destHost: "", destPort: "" });
        renderEditor();
        editor.querySelector<HTMLInputElement>(`#pf-fl-${draft.forwards.length - 1}`)?.focus();
        return;
      case "del-fwd": draft.forwards.splice(i, 1); break;
      case "find-routes": void findRoutes(); return;
      case "routes-close": routeFind = { kind: "idle" }; routeSeq++; renderEditor(); return;
      case "route-add": {
        if (routeFind.kind !== "done") return;
        const cidr = routeFind.items[i]?.cidr;
        if (cidr && !draft.cidrs.some((c) => c.cidr.trim() === cidr)) draft.cidrs.push({ cidr, enabled: true });
        break;
      }
      case "all-on": void setAll(true); return;
      case "all-off": void setAll(false); return;
      case "delete": void removeProfile(); return;
    }
    renderEditor();
  });

  const removeProfile = async () => {
    if (!draft) return;
    if (!confirmDelete) {
      confirmDelete = true;
      renderEditor();
      return;
    }
    try {
      await deleteProfile(draft.id);
    } catch (e) {
      confirmDelete = false;
      saveError = t("profiles.deleteFailed", { error: errorText(e) });
      renderEditor();
      return;
    }
    onChanged();
    await reload("");
  };

  editor.addEventListener("submit", (ev) => {
    ev.preventDefault();
    const submitter = (ev as SubmitEvent).submitter as HTMLButtonElement | null;
    void save(submitter?.value === "connect");
  });

  const save = async (thenConnect: boolean) => {
    if (!draft) return;
    submitted = true;
    saveError = "";
    saveOk = false;
    const hasError = [...messages().values()].some((m) => m.kind === "error");
    if (hasError) {
      confirmEmptyConnect = false;
      renderEditor();
      editor.querySelector<HTMLElement>("[aria-invalid=true]")?.focus();
      return;
    }
    const connectAfter = thenConnect && canSaveAndConnect();
    if (connectAfter && carriesNothing(draft) && !confirmEmptyConnect) {
      confirmEmptyConnect = true;
      renderEditor();
      return;
    }
    confirmEmptyConnect = false;
    const id = draft.id;
    try {
      await saveProfile(toProfile(draft));
    } catch (e) {
      saveError = errorText(e);
      renderEditor();
      return;
    }
    onChanged();
    if (connectAfter) {
      options.onSaveAndConnect(id);
      return;
    }
    await reload(id);
    saveOk = true;
    renderEditor();
  };

  return { update: renderList };
}
