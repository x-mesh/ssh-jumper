import { errorText, listSshHosts, resolveSshHost, saveProfile, testConnection } from "../api";
import { type ConnTest, connTestHtml, sshSettings } from "../conntest";
import { type Draft, applyHostDefaults, needsAdmin, newDraft, parsePort, toProfile } from "../draft";
import { checkCidrs, esc, icon, portError } from "../format";
import { t } from "../i18n";

/** 0은 소개, 1~3은 설정 단계. */
type Step = 0 | 1 | 2 | 3;
type Goal = "forward" | "range";

export interface OnboardingOptions {
  /** 저장한 프로필의 id. connectNow면 바로 연결한다. */
  onSaved: (profileId: string, connectNow: boolean) => void;
  onSkip: () => void;
  /** 경유 호스트·DNS처럼 온보딩에 없는 설정을 하러 프로필 화면으로 간다. */
  onAdvanced: () => void;
}

/** 960×640 창에서 1단계가 스크롤 없이 보이는 호스트 버튼 수. 나머지는 호스트 칸의 목록에서 고른다. */
const MAX_HOST_BUTTONS = 8;

export function mountOnboarding(root: HTMLElement, options: OnboardingOptions): void {
  let hosts: string[] = [];
  let step: Step = 0;
  // 이 앱의 기본 용도가 대역 전체라 먼저 고른다.
  let goal: Goal = "range";
  const draft: Draft = newDraft();
  let listen = "";
  let destHost = "";
  let destPort = "";
  let cidr = "";
  let submitted = false;
  let hostHint = "";
  let saving = false;
  let saveError = "";
  let connTest: ConnTest = { kind: "idle" };
  let connSeq = 0;

  const errors = (): Map<string, string> => {
    const out = new Map<string, string>();
    if (!submitted || step === 0) return out;
    const err = (key: string, text: string | null) => {
      if (text) out.set(key, text);
    };
    if (step === 1) {
      err("host", draft.host.trim() === "" ? t("profiles.hostRequired") : null);
      err("port", portError(parsePort(draft.port)));
    } else if (step === 2 && goal === "forward") {
      err("listen", portError(parsePort(listen)));
      err("destHost", destHost.trim() === "" ? t("profiles.destHostRequired") : null);
      err("destPort", portError(parsePort(destPort)));
    } else if (step === 2) {
      err("cidr", cidr.trim() === "" ? t("onboard.cidrRequired") : checkCidrs([cidr]).errors[0] ?? null);
    } else {
      err("name", draft.name.trim() === "" ? t("profiles.nameRequired") : null);
    }
    return out;
  };

  const field = (key: string, label: string, value: string, extra = "", cls = "") => `
    <div class="jk-field">
      <label class="jk-label" for="ob-${key}">${label}</label>
      <input class="jk-input sj-in ${cls}" id="ob-${key}" data-k="${key}" value="${esc(value)}" ${extra}>
      <p class="jk-error" data-msg="${key}" hidden></p>
    </div>`;

  const stepper = () => {
    const labels = [t("onboard.step1"), t("onboard.step2"), t("onboard.step3")];
    return `<ol class="sj-steps" aria-label="${esc(t("onboard.stepsAria"))}">${labels
      .map((l, i) => {
        const n = (i + 1) as Step;
        const state = n === step ? ' aria-current="step"' : "";
        return `<li${state} class="${n < step ? "sj-step-done" : ""}"><span>${n < step ? icon("check", "jk-i-s") : n}</span>${l}</li>`;
      })
      .join("")}</ol>`;
  };

  const stepIntro = () => `
      <h3 class="sj-ob-title">${t("onboard.introTitle")}</h3>
      <p>${t("onboard.introBody")}</p>
      <ul class="sj-ob-points">
        <li>${icon("globe")}<span><b>${t("onboard.point.range")}</b><span class="jk-hint">${t("onboard.point.rangeHelp")}</span></span></li>
        <li>${icon("pin")}<span><b>${t("onboard.point.forward")}</b><span class="jk-hint">${t("onboard.point.forwardHelp")}</span></span></li>
        <li>${icon("link")}<span><b>${t("onboard.point.key")}</b><span class="jk-hint">${t("onboard.point.keyHelp")}</span></span></li>
      </ul>`;

  const stepHost = () => {
    const shown = hosts.slice(0, MAX_HOST_BUTTONS);
    const picks = shown.length
      ? `<div style="display:flex;flex-wrap:wrap;gap:8px">${shown
          .map(
            (h) =>
              `<button type="button" class="jk-btn ${draft.host === h ? "jk-btn-primary" : "jk-btn-soft"} sj-mono" data-pick="${esc(h)}" aria-pressed="${draft.host === h}">${esc(h)}</button>`,
          )
          .join("")}</div>`
      : "";
    return `
      <h3 class="sj-ob-title">${t("onboard.hostTitle")}</h3>
      <p class="jk-hint" style="margin:0">${t(shown.length ? "onboard.hostBody" : "onboard.hostBodyNoConfig")}</p>
      ${picks}
      <div class="sj-ob-row">
        ${field("host", t("profiles.rowHost"), draft.host, `list="ob-hosts" autocomplete="off" placeholder="bastion.example.com"`)}
        ${field("user", t("profiles.rowUser"), draft.user, 'autocomplete="off"')}
        ${field("port", t("profiles.rowPort"), draft.port, 'inputmode="numeric"', "sj-mono")}
      </div>
      <datalist id="ob-hosts">${hosts.map((h) => `<option value="${esc(h)}"></option>`).join("")}</datalist>
      <p class="jk-hint sj-ob-hint" role="status" id="ob-host-hint">${esc(hostHint)}</p>
      <div class="sj-ob-test">
        <button type="button" class="jk-btn jk-btn-soft" id="ob-test-conn" data-act="test-conn" aria-disabled="${connTest.kind === "running"}">${icon("pulse")} ${t("conn.test")}</button>
        <div class="sj-conn" id="ob-conn" role="status">${connTestHtml(connTest)}</div>
      </div>`;
  };

  const stepTarget = () => `
      <h3 class="sj-ob-title">${t("onboard.targetTitle")}</h3>
      <div role="radiogroup" aria-label="${esc(t("onboard.targetTitle"))}" class="sj-ob-goals">
        ${(["range", "forward"] as Goal[])
          .map(
            (g) => `
          <label class="sj-ob-goal">
            <input type="radio" name="ob-goal" value="${g}" ${goal === g ? "checked" : ""}>
            <span><b>${t(`onboard.goal.${g}`)}</b><span class="jk-hint">${t(`onboard.goal.${g}Help`)}</span></span>
          </label>`,
          )
          .join("")}
      </div>
      ${
        goal === "forward"
          ? `<div class="sj-ob-row">
              ${field("listen", t("onboard.listen"), listen, 'inputmode="numeric" placeholder="15432"', "sj-mono")}
              ${field("destHost", t("onboard.destHost"), destHost, 'autocomplete="off" placeholder="db.internal"', "sj-mono")}
              ${field("destPort", t("onboard.destPort"), destPort, 'inputmode="numeric" placeholder="5432"', "sj-mono")}
            </div>`
          : `<div class="sj-ob-row">${field("cidr", t("onboard.cidr"), cidr, 'autocomplete="off" placeholder="10.20.0.0/16"', "sj-mono")}</div>`
      }`;

  const summary = () => {
    const via = draft.jump.length ? ` · ${t("onboard.via", { jump: draft.jump.join(" → ") })}` : "";
    const target =
      goal === "forward"
        ? t("onboard.summaryForward", { listen: listen.trim(), host: destHost.trim(), port: destPort.trim() })
        : t("onboard.summaryRange", { cidr: cidr.trim() });
    return `<dl class="jk-rows">
        <div><dt>${t("onboard.summaryHost")}</dt><dd class="sj-mono">${esc(`${draft.user ? `${draft.user}@` : ""}${draft.host}:${draft.port}`)}${esc(via)}</dd></div>
        <div><dt>${t("onboard.summaryTarget")}</dt><dd class="sj-mono">${esc(target)}</dd></div>
      </dl>`;
  };

  const stepConfirm = () => `
      <h3 class="sj-ob-title">${t("onboard.confirmTitle")}</h3>
      <div class="sj-ob-row">${field("name", t("profiles.rowName"), draft.name, 'autocomplete="off"')}</div>
      ${summary()}`;

  /** 주소·포트처럼 기술 값인 부제만 고정폭으로 쓴다. */
  const mapNode = (iconName: string, title: string, sub: string, set: boolean, extra = "", mono = true) =>
    `<div class="sj-ob-node ${set ? "is-set" : "is-empty"} ${extra}">${icon(iconName)}<div><b>${esc(title)}</b><small${mono ? ' class="sj-mono"' : ""}>${esc(sub)}</small></div></div>`;
  const mapLink = (set: boolean) => `<div class="sj-ob-link${set ? " is-set" : ""}"></div>`;

  /** 입력한 만큼 채워지는 연결 그림. 연결된 구간에만 흐름이 보인다. */
  const mapHtml = (): string => {
    if (step === 0) {
      return `<p class="jk-hint">${t("onboard.map.example")}</p>
        ${mapNode("user", t("onboard.map.mac"), "127.0.0.1", true)}${mapLink(true)}
        ${mapNode("globe", t("onboard.map.host"), "bastion.example.com", true)}${mapLink(true)}
        <div class="sj-ob-ends">
          ${mapNode("globe", t("onboard.goal.range"), "10.20.0.0/16", true, "is-end")}
          ${mapNode("pin", t("onboard.goal.forward"), "db.internal:5432", true, "is-end")}
        </div>`;
    }
    const hostSet = draft.host.trim() !== "";
    const pending = (forStep: Step) => t(step === forStep ? "onboard.map.fillHere" : "onboard.map.later");
    const targetValue =
      goal === "range"
        ? cidr.trim()
        : destHost.trim()
          ? `${destHost.trim()}${destPort.trim() ? `:${destPort.trim()}` : ""}`
          : "";
    const target = {
      set: targetValue !== "",
      title: t(goal === "range" ? "onboard.goal.range" : "onboard.goal.forward"),
      sub: targetValue || pending(2),
      icon: goal === "range" ? "globe" : "pin",
    };
    const mac = goal === "forward" && listen.trim() ? `127.0.0.1:${listen.trim()}` : "127.0.0.1";
    const hostSub = hostSet ? `${draft.user ? `${draft.user}@` : ""}${draft.host}:${draft.port}` : pending(1);
    const via = hostSet
      ? draft.jump.map((j) => `${mapNode("globe", j, t("onboard.map.via"), true, "is-via", false)}${mapLink(true)}`).join("")
      : "";
    return `<p class="jk-hint">${t("onboard.map.title")}</p>
      ${mapNode("user", t("onboard.map.mac"), mac, true)}${mapLink(hostSet)}
      ${via}${mapNode("globe", hostSet ? draft.host : t("onboard.map.host"), hostSub, hostSet, "", hostSet)}${mapLink(hostSet && target.set)}
      ${mapNode(target.icon, target.title, target.sub, target.set, "is-end", target.set)}`;
  };

  const updateMap = () => {
    const map = root.querySelector<HTMLElement>("#ob-map");
    if (map) map.innerHTML = mapHtml();
  };

  const render = () => {
    const body = step === 0 ? stepIntro() : step === 1 ? stepHost() : step === 2 ? stepTarget() : stepConfirm();
    const back = step > 0 ? `<button type="button" class="jk-btn" data-act="back">${t("onboard.back")}</button>` : "";
    const message = saveError
      ? `<p class="jk-error" role="alert">${icon("info", "jk-i-s")} ${esc(saveError)}</p>`
      : step === 3 && needsAdmin(currentDraft())
        ? `<p class="jk-hint">${t("profiles.connectNeedsAdmin")}</p>`
        : step === 1
          ? `<button type="button" class="jk-btn jk-btn-soft" data-act="advanced">${t("onboard.advanced")}</button>`
          : step === 0
            ? `<p class="jk-hint">${t("onboard.menubarNote")}</p>`
            : "";
    // Enter는 폼의 첫 submit 버튼을 누르므로, 관리자 암호 창까지 갈 수 있는 '저장하고 연결'은 뒤에 둔다.
    const forward =
      step === 0
        ? `<button type="submit" class="jk-btn jk-btn-primary">${t("onboard.start")}</button>`
        : step < 3
        ? `<button type="submit" class="jk-btn jk-btn-primary">${t("onboard.next")}</button>`
        : `<button type="submit" class="jk-btn" ${saving ? "disabled" : ""}>${icon("check")} ${t("profiles.save")}</button>
           <button type="submit" class="jk-btn jk-btn-primary" name="then" value="connect" ${saving ? "disabled" : ""}>${icon("link")} ${t("profiles.saveConnect")}</button>`;
    root.innerHTML = `
      <form class="sj-ob" novalidate>
        <div class="sj-ob-head">
          <div class="jk-shell-brand"><i aria-hidden="true"></i> ssh-jumper</div>
          ${step > 0 ? stepper() : ""}
          <button type="button" class="jk-btn jk-btn-soft" data-act="skip">${t("onboard.skip")}</button>
        </div>
        <div class="sj-ob-split">
          <div class="sj-ob-body">${body}</div>
          <aside class="sj-ob-map" aria-label="${esc(t("onboard.map.aria"))}">
            <div class="sj-ob-map-fx" aria-hidden="true"><div class="jk-fx jk-fx-beams" data-playing="true"><div class="jk-fx-art"><div class="jk-fx-flow"><i></i><i></i><i></i><i></i></div></div></div></div>
            <div class="sj-ob-map-body" id="ob-map">${mapHtml()}</div>
          </aside>
        </div>
        <div class="sj-ob-foot">${back}<div class="sj-grow">${message}</div>${forward}</div>
      </form>`;
    applyErrors();
  };

  const applyErrors = () => {
    const all = errors();
    root.querySelectorAll<HTMLElement>("[data-msg]").forEach((el) => {
      const text = all.get(el.dataset.msg!);
      el.hidden = !text;
      el.innerHTML = text ? `${icon("info", "jk-i-s")} ${esc(text)}` : "";
      const control = el.previousElementSibling;
      if (text) control?.setAttribute("aria-invalid", "true");
      else control?.removeAttribute("aria-invalid");
    });
    return all.size === 0;
  };

  const currentDraft = (): Draft => ({
    ...draft,
    forwards:
      goal === "forward" ? [{ kind: "local", bind: "127.0.0.1", listen, destHost, destPort }] : [],
    cidrs: goal === "range" ? [{ cidr, enabled: true }] : [],
  });

  /** 1단계 칸을 제자리에서 고친다. 다시 그리면 입력 칸을 떠나며 누른 '다음' 클릭이 사라진다. */
  const syncHostFields = () => {
    if (step !== 1) return;
    const set = (id: string, value: string) => {
      const el = root.querySelector<HTMLInputElement>(id);
      if (el && el.value !== value) el.value = value;
    };
    set("#ob-host", draft.host);
    set("#ob-user", draft.user);
    set("#ob-port", draft.port);
    root.querySelectorAll<HTMLElement>("[data-pick]").forEach((b) => {
      const on = b.dataset.pick === draft.host;
      b.classList.toggle("jk-btn-primary", on);
      b.classList.toggle("jk-btn-soft", !on);
      b.setAttribute("aria-pressed", String(on));
    });
    const hint = root.querySelector<HTMLElement>("#ob-host-hint");
    if (hint) hint.textContent = hostHint;
    applyErrors();
    updateMap();
  };

  const showConnTest = () => {
    const box = root.querySelector<HTMLElement>("#ob-conn");
    if (box) box.innerHTML = connTestHtml(connTest);
    root.querySelector("#ob-test-conn")?.setAttribute("aria-disabled", String(connTest.kind === "running"));
  };

  const resetConnTest = () => {
    if (connTest.kind === "idle") return;
    connTest = { kind: "idle" };
    connSeq++;
    showConnTest();
  };

  /** 다음 단계로 가는 데 필요하지 않다. 결과는 참고용이라 실패해도 단계를 막지 않는다. */
  const runConnTest = async () => {
    if (connTest.kind === "running") return;
    const blocked = draft.host.trim() === "" ? t("profiles.findRoutesNeedHost") : portError(parsePort(draft.port));
    if (blocked) {
      connTest = { kind: "error", text: blocked };
      showConnTest();
      return;
    }
    const seq = ++connSeq;
    const host = draft.host.trim();
    connTest = { kind: "running", host };
    showConnTest();
    try {
      await testConnection(toProfile(draft).ssh);
      if (seq !== connSeq) return;
      connTest = { kind: "ok", host };
    } catch (e) {
      if (seq !== connSeq) return;
      connTest = { kind: "error", text: errorText(e) };
    }
    showConnTest();
  };

  const pickHost = (alias: string) => {
    resetConnTest();
    draft.host = alias;
    if (draft.name === "" || hosts.includes(draft.name)) draft.name = alias;
    hostHint = "";
    syncHostFields();
    if (alias.trim() === "") return;
    void resolveSshHost(alias, null)
      .then((h) => {
        // 응답을 기다리는 동안 다른 호스트를 골랐으면 버린다.
        if (draft.host !== alias) return;
        const before = sshSettings(draft);
        applyHostDefaults(draft, h, true);
        if (sshSettings(draft) !== before) resetConnTest();
        hostHint = h.jump.length
          ? t("onboard.hostFilledVia", { alias, jump: h.jump.join(" → ") })
          : t("profiles.hostFilled", { alias });
        syncHostFields();
      })
      .catch((e) => {
        if (draft.host !== alias) return;
        hostHint = t("profiles.hostFillFailed", { error: errorText(e) });
        syncHostFields();
      });
  };

  const focusFirst = () => {
    const invalid = root.querySelector<HTMLElement>("[aria-invalid=true]");
    (invalid ?? root.querySelector<HTMLElement>(".sj-ob-body input:not([type=radio])"))?.focus();
  };

  root.addEventListener("input", (ev) => {
    const el = ev.target as HTMLInputElement;
    switch (el.dataset.k) {
      case "host": draft.host = el.value; resetConnTest(); break;
      case "user": draft.user = el.value; resetConnTest(); break;
      case "port": draft.port = el.value; resetConnTest(); break;
      case "listen": listen = el.value; break;
      case "destHost": destHost = el.value; break;
      case "destPort": destPort = el.value; break;
      case "cidr": cidr = el.value; break;
      case "name": draft.name = el.value; break;
    }
    if (el.name === "ob-goal") {
      goal = el.value as Goal;
      submitted = false;
      render();
      return;
    }
    applyErrors();
    updateMap();
  });

  root.addEventListener("change", (ev) => {
    const el = ev.target as HTMLInputElement;
    if (el.dataset.k === "host" && el.value.trim() !== "") pickHost(el.value.trim());
  });

  root.addEventListener("click", (ev) => {
    const btn = (ev.target as HTMLElement).closest<HTMLElement>("[data-pick],[data-act]");
    if (!btn) return;
    if (btn.dataset.pick !== undefined) {
      pickHost(btn.dataset.pick);
      return;
    }
    if (btn.dataset.act === "back" && step > 0) {
      step = (step - 1) as Step;
      submitted = false;
      saveError = "";
      render();
      focusFirst();
    } else if (btn.dataset.act === "test-conn") {
      void runConnTest();
    } else if (btn.dataset.act === "advanced") {
      options.onAdvanced();
    } else if (btn.dataset.act === "skip") {
      options.onSkip();
    }
  });

  root.addEventListener("submit", (ev) => {
    ev.preventDefault();
    if (saving) return;
    submitted = true;
    if (!applyErrors()) {
      focusFirst();
      return;
    }
    submitted = false;
    if (step < 3) {
      step = (step + 1) as Step;
      render();
      focusFirst();
      return;
    }
    const submitter = (ev as SubmitEvent).submitter as HTMLButtonElement | null;
    void save(submitter?.value === "connect");
  });

  const save = async (connectNow: boolean) => {
    saving = true;
    saveError = "";
    render();
    const profile = toProfile(currentDraft());
    try {
      await saveProfile(profile);
    } catch (e) {
      saving = false;
      saveError = errorText(e);
      render();
      return;
    }
    options.onSaved(profile.id, connectNow);
  };

  render();
  void listSshHosts(null)
    .then((list) => {
      hosts = list;
      if (step === 1) render();
    })
    // 호스트 목록은 고르기 편하라고 보여줄 뿐이라, 못 읽으면 직접 적게 둔다.
    .catch(() => {});
}
