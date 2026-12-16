//! 메뉴 막대 메뉴를 muda로 직접 만들고 첫 줄에 스위치가 든 뷰를 넣는다.
//! Tauri 메뉴는 NSMenu를 내주지 않아 사용자 정의 뷰를 넣을 수 없다.
//! 이 모듈의 함수는 모두 메인 스레드에서 불러야 한다.

use std::cell::{Cell, OnceCell};

use muda::{CheckMenuItem, ContextMenu, Menu, MenuItem, PredefinedMenuItem};
use objc2::rc::Retained;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSBezierPath, NSColor, NSEvent, NSFont, NSMenu, NSMenuItem,
    NSTextField, NSView,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use muda::accelerator::Accelerator;
use ssh_jumper_core::tray_model::{ID_QUIT, ID_SHOW, ItemKind, MenuItem as ModelItem};

const HEADER_WIDTH: f64 = 260.0;
const HEADER_HEIGHT: f64 = 48.0;
const PAD_LEFT: f64 = 20.0;
const PAD_RIGHT: f64 = 14.0;

const SWITCH_SIZE: NSSize = NSSize::new(40.0, 24.0);
const KNOB_INSET: f64 = 2.0;

pub struct SwitchIvars {
    on: Cell<bool>,
    enabled: Cell<bool>,
    on_toggle: Box<dyn Fn(bool)>,
}

// 메뉴 창은 활성 창이 아니어서 NSSwitch가 켜져도 회색으로 그려진다. 켜짐을 파란색으로 보이려고 직접 그린다.
define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "SshJumperPillSwitch"]
    #[ivars = SwitchIvars]
    pub struct PillSwitch;

    impl PillSwitch {
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let ivars = self.ivars();
            let bounds = self.bounds();
            let radius = bounds.size.height / 2.0;
            let track = if ivars.on.get() {
                NSColor::systemBlueColor()
            } else {
                NSColor::systemGrayColor().colorWithAlphaComponent(0.35)
            };
            let alpha = if ivars.enabled.get() { 1.0 } else { 0.4 };
            track.colorWithAlphaComponent(track.alphaComponent() * alpha).setFill();
            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(bounds, radius, radius).fill();

            let knob_d = bounds.size.height - KNOB_INSET * 2.0;
            let knob_x = if ivars.on.get() {
                bounds.size.width - KNOB_INSET - knob_d
            } else {
                KNOB_INSET
            };
            let knob = NSRect::new(NSPoint::new(knob_x, KNOB_INSET), NSSize::new(knob_d, knob_d));
            NSColor::whiteColor().colorWithAlphaComponent(alpha).setFill();
            NSBezierPath::bezierPathWithOvalInRect(knob).fill();
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        // 메뉴 안의 뷰는 mouseUp으로 누름을 받는다.
        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, _event: &NSEvent) {
            let ivars = self.ivars();
            if !ivars.enabled.get() {
                return;
            }
            let on = !ivars.on.get();
            ivars.on.set(on);
            self.setNeedsDisplay(true);
            (ivars.on_toggle)(on);
        }
    }
);

impl PillSwitch {
    fn new(mtm: MainThreadMarker, on_toggle: Box<dyn Fn(bool)>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(SwitchIvars {
            on: Cell::new(false),
            enabled: Cell::new(true),
            on_toggle,
        });
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), SWITCH_SIZE);
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }

    fn set(&self, on: bool, enabled: bool) {
        self.ivars().on.set(on);
        self.ivars().enabled.set(enabled);
        self.setNeedsDisplay(true);
    }
}

/// 스위치 줄. 메뉴를 다시 만들어도 같은 객체를 옮겨 쓰므로, 열린 메뉴에서도 상태가 바로 바뀐다.
pub struct Header {
    item: Retained<NSMenuItem>,
    title: Retained<NSTextField>,
    detail: Retained<NSTextField>,
    switch: Retained<PillSwitch>,
}

thread_local! {
    static HEADER: OnceCell<Header> = const { OnceCell::new() };
}

fn label(mtm: MainThreadMarker, font: Retained<NSFont>, color: Retained<NSColor>) -> Retained<NSTextField> {
    let field = NSTextField::labelWithString(&NSString::from_str(""), mtm);
    field.setFont(Some(&font));
    field.setTextColor(Some(&color));
    field.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
    field
}

impl Header {
    fn new(mtm: MainThreadMarker, on_toggle: Box<dyn Fn(bool)>) -> Self {
        let view = NSView::initWithFrame(
            NSView::alloc(mtm),
            NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(HEADER_WIDTH, HEADER_HEIGHT)),
        );
        view.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);

        let switch = PillSwitch::new(mtm, on_toggle);
        let size = SWITCH_SIZE;
        switch.setFrame(NSRect::new(
            NSPoint::new(HEADER_WIDTH - PAD_RIGHT - size.width, ((HEADER_HEIGHT - size.height) / 2.0).round()),
            size,
        ));
        switch.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin);

        let text_width = HEADER_WIDTH - PAD_LEFT - PAD_RIGHT - size.width - 8.0;
        let title = label(mtm, NSFont::boldSystemFontOfSize(13.0), NSColor::labelColor());
        title.setFrame(NSRect::new(NSPoint::new(PAD_LEFT, 24.0), NSSize::new(text_width, 17.0)));
        let detail = label(mtm, NSFont::systemFontOfSize(11.0), NSColor::secondaryLabelColor());
        detail.setFrame(NSRect::new(NSPoint::new(PAD_LEFT, 8.0), NSSize::new(text_width, 15.0)));

        view.addSubview(&title);
        view.addSubview(&detail);
        view.addSubview(&switch);

        let item = NSMenuItem::new(mtm);
        item.setView(Some(&view));
        Header { item, title, detail, switch }
    }

    fn update(&self, model: &ModelItem) {
        self.title.setStringValue(&NSString::from_str(&model.label));
        self.detail.setStringValue(&NSString::from_str(&model.detail));
        self.switch.set(model.checked, model.enabled);
    }
}

/// 스위치를 누르면 부를 함수를 정한다. 앱을 시작할 때 한 번만 부른다.
pub fn init_header(mtm: MainThreadMarker, on_toggle: Box<dyn Fn(bool)>) {
    HEADER.with(|cell| {
        let _ = cell.set(Header::new(mtm, on_toggle));
    });
}

/// 스위치 줄만 고친다. 메뉴가 열려 있어도 바로 보인다.
pub fn update_header(items: &[ModelItem]) {
    let Some(model) = items.iter().find(|i| i.kind == ItemKind::Switch) else {
        return;
    };
    HEADER.with(|cell| {
        if let Some(header) = cell.get() {
            header.update(model);
        }
    });
}

/// macOS 메뉴 막대 앱의 관례대로 설정은 ⌘,, 종료는 ⌘Q를 붙인다.
fn shortcut(id: &str) -> Option<Accelerator> {
    let key = match id {
        ID_SHOW => "CmdOrCtrl+Comma",
        ID_QUIT => "CmdOrCtrl+Q",
        _ => return None,
    };
    key.parse().ok()
}

/// 스위치 줄을 뺀 나머지를 muda 메뉴로 만들고 맨 위에 스위치 줄을 붙인다.
pub fn build(items: &[ModelItem]) -> Result<Menu, muda::Error> {
    let menu = Menu::new();
    for item in items {
        match item.kind {
            ItemKind::Switch => {}
            ItemKind::Check => menu.append(&CheckMenuItem::with_id(
                item.id.as_str(),
                &item.label,
                item.enabled,
                item.checked,
                None,
            ))?,
            ItemKind::Action | ItemKind::Info => menu.append(&MenuItem::with_id(
                item.id.as_str(),
                &item.label,
                item.enabled,
                shortcut(&item.id),
            ))?,
            ItemKind::Separator => menu.append(&PredefinedMenuItem::separator())?,
        }
    }
    update_header(items);
    HEADER.with(|cell| {
        if let Some(header) = cell.get() {
            // 스위치 줄은 이 모듈이 만든 NSMenuItem이고 메인 스레드에서만 다룬다.
            if let Some(old) = unsafe { header.item.menu() } {
                old.removeItem(&header.item);
            }
            let ns_menu: &NSMenu = unsafe { &*menu.ns_menu().cast::<NSMenu>() };
            ns_menu.insertItem_atIndex(&header.item, 0);
        }
    });
    Ok(menu)
}
