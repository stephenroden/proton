use crate::app::assets::{MissingAsset, RequiredAsset};
use crate::app::config::{
    DfsChipKind, DriveConfig, MachineKind, SecondProcessorKind, StartupConfig, file_name_label,
    rom_title_from_file,
};
use anyhow::Result;
use std::sync::OnceLock;

#[repr(C)]
struct NsPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
struct NsSize {
    width: f64,
    height: f64,
}

#[repr(C)]
struct NsRect {
    origin: NsPoint,
    size: NsSize,
}

fn ns_rect(x: f64, y: f64, width: f64, height: f64) -> NsRect {
    NsRect {
        origin: NsPoint { x, y },
        size: NsSize { width, height },
    }
}

unsafe fn ns_string(text: &str) -> *mut objc::runtime::Object {
    use objc::{class, msg_send, sel, sel_impl};

    let string: *mut objc::runtime::Object = msg_send![class!(NSString), alloc];
    let string: *mut objc::runtime::Object = msg_send![
        string,
        initWithBytes: text.as_ptr() as *const std::ffi::c_void
        length: text.len()
        encoding: 4usize
    ];
    string
}

pub fn show_error_alert(title: &str, message: &str) {
    use objc::runtime::Object;
    use objc::{class, msg_send, sel, sel_impl};
    unsafe {
        let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
        let _: () = msg_send![app, finishLaunching];
        let _: () = msg_send![app, activateIgnoringOtherApps: 1u8];
        let alert: *mut Object = msg_send![class!(NSAlert), alloc];
        let alert: *mut Object = msg_send![alert, init];
        let _: () = msg_send![alert, setMessageText: ns_string(title)];
        let _: () = msg_send![alert, setInformativeText: ns_string(message)];
        let _: () = msg_send![alert, addButtonWithTitle: ns_string("OK")];
        let window: *mut Object = msg_send![alert, window];
        let _: () = msg_send![window, orderFrontRegardless];
        let _: () = msg_send![window, makeKeyAndOrderFront: std::ptr::null_mut::<Object>()];
        let _: isize = msg_send![alert, runModal];
    }
}

unsafe fn add_label(parent: *mut objc::runtime::Object, text: &str, x: f64, y: f64, width: f64) {
    use objc::{class, msg_send, sel, sel_impl};

    let label: *mut objc::runtime::Object = msg_send![class!(NSTextField), alloc];
    let label: *mut objc::runtime::Object =
        msg_send![label, initWithFrame: ns_rect(x, y, width, 20.0)];
    let _: () = msg_send![label, setStringValue: unsafe { ns_string(text) }];
    let _: () = msg_send![label, setBezeled: 0u8];
    let _: () = msg_send![label, setDrawsBackground: 0u8];
    let _: () = msg_send![label, setEditable: 0u8];
    let _: () = msg_send![label, setSelectable: 0u8];
    let _: () = msg_send![parent, addSubview: label];
}

unsafe fn add_popup(
    parent: *mut objc::runtime::Object,
    items: &[&str],
    selected_index: usize,
    x: f64,
    y: f64,
    width: f64,
    enabled: bool,
) -> *mut objc::runtime::Object {
    use objc::{class, msg_send, sel, sel_impl};

    let popup: *mut objc::runtime::Object = msg_send![class!(NSPopUpButton), alloc];
    let popup: *mut objc::runtime::Object =
        msg_send![popup, initWithFrame: ns_rect(x, y, width, 26.0) pullsDown: 0u8];
    for item in items {
        let _: () = msg_send![popup, addItemWithTitle: unsafe { ns_string(item) }];
    }
    let _: () = msg_send![popup, selectItemAtIndex: selected_index as isize];
    let _: () = msg_send![popup, setEnabled: if enabled { 1u8 } else { 0u8 }];
    let _: () = msg_send![parent, addSubview: popup];
    popup
}

unsafe fn add_checkbox(
    parent: *mut objc::runtime::Object,
    text: &str,
    checked: bool,
    x: f64,
    y: f64,
    width: f64,
    enabled: bool,
) -> *mut objc::runtime::Object {
    use objc::{class, msg_send, sel, sel_impl};

    let button: *mut objc::runtime::Object = msg_send![class!(NSButton), alloc];
    let button: *mut objc::runtime::Object =
        msg_send![button, initWithFrame: ns_rect(x, y, width, 22.0)];
    let _: () = msg_send![button, setButtonType: 3usize];
    let _: () = msg_send![button, setTitle: unsafe { ns_string(text) }];
    let _: () = msg_send![button, setState: if checked { 1isize } else { 0isize }];
    let _: () = msg_send![button, setEnabled: if enabled { 1u8 } else { 0u8 }];
    let _: () = msg_send![parent, addSubview: button];
    button
}

unsafe fn add_text_input(
    parent: *mut objc::runtime::Object,
    text: &str,
    x: f64,
    y: f64,
    width: f64,
) -> *mut objc::runtime::Object {
    use objc::{class, msg_send, sel, sel_impl};

    let field: *mut objc::runtime::Object = msg_send![class!(NSTextField), alloc];
    let field: *mut objc::runtime::Object =
        msg_send![field, initWithFrame: ns_rect(x, y, width, 24.0)];
    let _: () = msg_send![field, setStringValue: unsafe { ns_string(text) }];
    let _: () = msg_send![parent, addSubview: field];
    field
}

unsafe fn add_wrapped_label(
    parent: *mut objc::runtime::Object,
    text: &str,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    red: bool,
) {
    use objc::{class, msg_send, sel, sel_impl};

    let label: *mut objc::runtime::Object = msg_send![class!(NSTextField), alloc];
    let label: *mut objc::runtime::Object =
        msg_send![label, initWithFrame: ns_rect(x, y, width, height)];
    let _: () = msg_send![label, setStringValue: unsafe { ns_string(text) }];
    let _: () = msg_send![label, setBezeled: 0u8];
    let _: () = msg_send![label, setDrawsBackground: 0u8];
    let _: () = msg_send![label, setEditable: 0u8];
    let _: () = msg_send![label, setSelectable: 0u8];
    let _: () = msg_send![label, setUsesSingleLineMode: 0u8];
    let cell: *mut objc::runtime::Object = msg_send![label, cell];
    let _: () = msg_send![cell, setWraps: 1u8];
    if red {
        let red_colour: *mut objc::runtime::Object = msg_send![class!(NSColor), systemRedColor];
        let _: () = msg_send![label, setTextColor: red_colour];
    }
    let _: () = msg_send![parent, addSubview: label];
}

unsafe fn add_action_button(
    parent: *mut objc::runtime::Object,
    text: &str,
    x: f64,
    y: f64,
    width: f64,
    target: *mut objc::runtime::Object,
    action: objc::runtime::Sel,
    key_equivalent: Option<&str>,
) -> *mut objc::runtime::Object {
    use objc::{class, msg_send, sel, sel_impl};

    let button: *mut objc::runtime::Object = msg_send![class!(NSButton), alloc];
    let button: *mut objc::runtime::Object =
        msg_send![button, initWithFrame: ns_rect(x, y, width, 30.0)];
    let _: () = msg_send![button, setTitle: unsafe { ns_string(text) }];
    let _: () = msg_send![button, setBezelStyle: 1isize];
    let _: () = msg_send![button, setTarget: target];
    let _: () = msg_send![button, setAction: action];
    if let Some(key) = key_equivalent {
        let _: () = msg_send![button, setKeyEquivalent: unsafe { ns_string(key) }];
    }
    let _: () = msg_send![parent, addSubview: button];
    button
}

mod rom_bank_dialog {
    use std::path::PathBuf;
    use std::sync::Mutex;

    pub struct State {
        pub paths: [Option<PathBuf>; 16],
        pub sram_slots: [bool; 16],
        pub title_label_ptrs: [usize; 16],
        pub file_label_ptrs: [usize; 16],
        pub sram_checkbox_ptrs: [usize; 16],
        pub os_rom_path: Option<PathBuf>,
        pub os_rom_label_ptr: usize,
        pub second_processor_rom_path: Option<PathBuf>,
        pub second_processor_rom_label_ptr: usize,
    }

    impl State {
        pub fn new(
            paths: [Option<PathBuf>; 16],
            sram_slots: [bool; 16],
            os_rom_path: Option<PathBuf>,
            second_processor_rom_path: Option<PathBuf>,
        ) -> Self {
            Self {
                paths,
                sram_slots,
                title_label_ptrs: [0usize; 16],
                file_label_ptrs: [0usize; 16],
                sram_checkbox_ptrs: [0usize; 16],
                os_rom_path,
                os_rom_label_ptr: 0,
                second_processor_rom_path,
                second_processor_rom_label_ptr: 0,
            }
        }
    }

    pub static DIALOG_STATE: Mutex<Option<State>> = Mutex::new(None);
}

mod asset_download_dialog {
    use super::RequiredAsset;
    use std::sync::Mutex;

    pub struct State {
        pub required_assets: Vec<RequiredAsset>,
        pub optional_assets: Vec<RequiredAsset>,
        pub checkbox_ptrs: Vec<usize>,
        pub result: Option<Option<Vec<RequiredAsset>>>,
    }

    impl State {
        pub fn new(
            required_assets: Vec<RequiredAsset>,
            optional_assets: Vec<RequiredAsset>,
        ) -> Self {
            Self {
                required_assets,
                optional_assets,
                checkbox_ptrs: Vec::new(),
                result: None,
            }
        }
    }

    pub static DIALOG_STATE: Mutex<Option<State>> = Mutex::new(None);
}

fn asset_download_button_class() -> &'static objc::runtime::Class {
    use objc::declare::ClassDecl;
    use objc::runtime::{Object, Sel};
    #[allow(unused_imports)]
    use objc::sel_impl;

    static CLASS: OnceLock<&'static objc::runtime::Class> = OnceLock::new();
    CLASS.get_or_init(|| {
        extern "C" fn download_clicked(_this: &mut Object, _sel: Sel, sender: *mut Object) {
            use objc::{class, msg_send, sel, sel_impl};
            unsafe {
                let window: *mut Object = msg_send![sender, window];
                let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
                if let Ok(mut guard) = asset_download_dialog::DIALOG_STATE.lock() {
                    if let Some(ref mut state) = *guard {
                        let mut selected = state.required_assets.clone();
                        for (index, asset) in state.optional_assets.iter().copied().enumerate() {
                            let checkbox =
                                state.checkbox_ptrs.get(index).copied().unwrap_or(0) as *mut Object;
                            if checkbox.is_null() {
                                continue;
                            }
                            let checked: isize = msg_send![checkbox, state];
                            if checked != 0 {
                                selected.push(asset);
                            }
                        }
                        state.result = Some(Some(selected));
                    }
                }
                let _: () = msg_send![app, stopModalWithCode: 1isize];
                let _: () = msg_send![window, orderOut: std::ptr::null_mut::<Object>()];
            }
        }

        extern "C" fn cancel_clicked(_this: &mut Object, _sel: Sel, sender: *mut Object) {
            use objc::{class, msg_send, sel, sel_impl};
            unsafe {
                let window: *mut Object = msg_send![sender, window];
                let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
                if let Ok(mut guard) = asset_download_dialog::DIALOG_STATE.lock() {
                    if let Some(ref mut state) = *guard {
                        state.result = Some(None);
                    }
                }
                let _: () = msg_send![app, stopModalWithCode: 0isize];
                let _: () = msg_send![window, orderOut: std::ptr::null_mut::<Object>()];
            }
        }

        let superclass = objc::class!(NSObject);
        let mut decl = ClassDecl::new("ProtonAssetDownloadButtonTarget", superclass).unwrap();
        unsafe {
            decl.add_method(
                objc::sel!(downloadClicked:),
                download_clicked as extern "C" fn(&mut Object, Sel, *mut Object),
            );
            decl.add_method(
                objc::sel!(cancelClicked:),
                cancel_clicked as extern "C" fn(&mut Object, Sel, *mut Object),
            );
        }
        decl.register()
    })
}

fn rom_slot_button_class() -> &'static objc::runtime::Class {
    use objc::declare::ClassDecl;
    use objc::runtime::{Object, Sel};
    #[allow(unused_imports)]
    use objc::sel_impl;

    static CLASS: OnceLock<&'static objc::runtime::Class> = OnceLock::new();
    CLASS.get_or_init(|| {
        extern "C" fn browse_clicked(_this: &mut Object, _sel: Sel, sender: *mut Object) {
            use objc::{msg_send, sel, sel_impl};
            unsafe {
                let slot: isize = msg_send![sender, tag];
                let slot = slot as usize;
                if slot >= 16 {
                    return;
                }
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("BBC ROM", &["rom"])
                    .pick_file()
                {
                    let title = rom_title_from_file(&path);
                    let filename = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();

                    if let Ok(mut guard) = rom_bank_dialog::DIALOG_STATE.lock() {
                        if let Some(ref mut state) = *guard {
                            state.paths[slot] = Some(path);
                            let title_ptr = state.title_label_ptrs[slot] as *mut Object;
                            let file_ptr = state.file_label_ptrs[slot] as *mut Object;
                            if !title_ptr.is_null() {
                                let _: () = msg_send![title_ptr, setStringValue: ns_string(&title)];
                            }
                            if !file_ptr.is_null() {
                                let _: () =
                                    msg_send![file_ptr, setStringValue: ns_string(&filename)];
                            }
                        }
                    }
                }
            }
        }

        extern "C" fn clear_clicked(_this: &mut Object, _sel: Sel, sender: *mut Object) {
            use objc::{msg_send, sel, sel_impl};
            unsafe {
                let slot: isize = msg_send![sender, tag];
                let slot = slot as usize;
                if slot >= 16 {
                    return;
                }

                if let Ok(mut guard) = rom_bank_dialog::DIALOG_STATE.lock() {
                    if let Some(ref mut state) = *guard {
                        state.paths[slot] = None;
                        let title_ptr = state.title_label_ptrs[slot] as *mut Object;
                        let file_ptr = state.file_label_ptrs[slot] as *mut Object;
                        if !title_ptr.is_null() {
                            let _: () = msg_send![title_ptr, setStringValue: ns_string("")];
                        }
                        if !file_ptr.is_null() {
                            let _: () = msg_send![file_ptr, setStringValue: ns_string("")];
                        }
                    }
                }
            }
        }

        let superclass = objc::class!(NSObject);
        let mut decl = ClassDecl::new("BbcRomSlotButtonTarget", superclass).unwrap();
        unsafe {
            decl.add_method(
                objc::sel!(browseClicked:),
                browse_clicked as extern "C" fn(&mut Object, Sel, *mut Object),
            );
            decl.add_method(
                objc::sel!(clearClicked:),
                clear_clicked as extern "C" fn(&mut Object, Sel, *mut Object),
            );
        }
        decl.register()
    })
}

fn rom_slot_sram_class() -> &'static objc::runtime::Class {
    use objc::declare::ClassDecl;
    use objc::runtime::{Object, Sel};
    #[allow(unused_imports)]
    use objc::sel_impl;

    static CLASS: OnceLock<&'static objc::runtime::Class> = OnceLock::new();
    CLASS.get_or_init(|| {
        extern "C" fn sram_clicked(_this: &mut Object, _sel: Sel, sender: *mut Object) {
            use objc::{msg_send, sel, sel_impl};
            unsafe {
                let slot: isize = msg_send![sender, tag];
                let slot = slot as usize;
                if slot >= 16 {
                    return;
                }
                let state: isize = msg_send![sender, state];
                if let Ok(mut guard) = rom_bank_dialog::DIALOG_STATE.lock() {
                    if let Some(ref mut s) = *guard {
                        s.sram_slots[slot] = state != 0;
                    }
                }
            }
        }

        let superclass = objc::class!(NSObject);
        let mut decl = ClassDecl::new("BbcRomSlotSramTarget", superclass).unwrap();
        unsafe {
            decl.add_method(
                objc::sel!(sramClicked:),
                sram_clicked as extern "C" fn(&mut Object, Sel, *mut Object),
            );
        }
        decl.register()
    })
}

fn os_rom_button_class() -> &'static objc::runtime::Class {
    use objc::declare::ClassDecl;
    use objc::runtime::{Object, Sel};
    #[allow(unused_imports)]
    use objc::sel_impl;

    static CLASS: OnceLock<&'static objc::runtime::Class> = OnceLock::new();
    CLASS.get_or_init(|| {
        extern "C" fn browse_clicked(_this: &mut Object, _sel: Sel, _sender: *mut Object) {
            use objc::{msg_send, sel, sel_impl};
            unsafe {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("BBC ROM", &["rom", "bin"])
                    .pick_file()
                {
                    let filename = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    if let Ok(mut guard) = rom_bank_dialog::DIALOG_STATE.lock() {
                        if let Some(ref mut state) = *guard {
                            state.os_rom_path = Some(path);
                            let label_ptr = state.os_rom_label_ptr as *mut Object;
                            if !label_ptr.is_null() {
                                let _: () =
                                    msg_send![label_ptr, setStringValue: ns_string(&filename)];
                            }
                        }
                    }
                }
            }
        }

        let superclass = objc::class!(NSObject);
        let mut decl = ClassDecl::new("BbcOsRomButtonTarget", superclass).unwrap();
        unsafe {
            decl.add_method(
                objc::sel!(browseClicked:),
                browse_clicked as extern "C" fn(&mut Object, Sel, *mut Object),
            );
        }
        decl.register()
    })
}

fn second_processor_rom_button_class() -> &'static objc::runtime::Class {
    use objc::declare::ClassDecl;
    use objc::runtime::{Object, Sel};
    #[allow(unused_imports)]
    use objc::sel_impl;

    static CLASS: OnceLock<&'static objc::runtime::Class> = OnceLock::new();
    CLASS.get_or_init(|| {
        extern "C" fn browse_clicked(_this: &mut Object, _sel: Sel, _sender: *mut Object) {
            use objc::{msg_send, sel, sel_impl};
            unsafe {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("Tube ROM", &["rom", "bin"])
                    .pick_file()
                {
                    let filename = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    if let Ok(mut guard) = rom_bank_dialog::DIALOG_STATE.lock() {
                        if let Some(ref mut state) = *guard {
                            state.second_processor_rom_path = Some(path);
                            let label_ptr = state.second_processor_rom_label_ptr as *mut Object;
                            if !label_ptr.is_null() {
                                let _: () =
                                    msg_send![label_ptr, setStringValue: ns_string(&filename)];
                            }
                        }
                    }
                }
            }
        }

        let superclass = objc::class!(NSObject);
        let mut decl = ClassDecl::new("BbcSecondProcessorRomButtonTarget", superclass).unwrap();
        unsafe {
            decl.add_method(
                objc::sel!(browseClicked:),
                browse_clicked as extern "C" fn(&mut Object, Sel, *mut Object),
            );
        }
        decl.register()
    })
}

pub fn show_startup_config_dialog(initial: &StartupConfig) -> Result<Option<StartupConfig>> {
    use objc::runtime::Object;
    use objc::{class, msg_send, sel, sel_impl};

    unsafe {
        let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
        let _: () = msg_send![app, finishLaunching];
        let _: () = msg_send![app, activateIgnoringOtherApps: 1u8];

        let alert: *mut Object = msg_send![class!(NSAlert), alloc];
        let alert: *mut Object = msg_send![alert, init];
        let _: () = msg_send![alert, setMessageText: ns_string("Acorn Proton Configuration")];
        let _: () = msg_send![
            alert,
            setInformativeText: ns_string(
                "Select the initial machine configuration. Single-choice hardware controls remain placeholders where the emulator core does not yet support alternatives."
            )
        ];
        let _: () = msg_send![alert, addButtonWithTitle: ns_string("Start")];
        let _: () = msg_send![alert, addButtonWithTitle: ns_string("Cancel")];
        let alert_window: *mut Object = msg_send![alert, window];
        let _: () = msg_send![alert_window, orderFrontRegardless];
        let _: () = msg_send![alert_window, makeKeyAndOrderFront: std::ptr::null_mut::<Object>()];

        let tab_view: *mut Object = msg_send![class!(NSTabView), alloc];
        let tab_view: *mut Object =
            msg_send![tab_view, initWithFrame: ns_rect(0.0, 0.0, 500.0, 390.0)];

        let config_tab: *mut Object = msg_send![class!(NSTabViewItem), alloc];
        let config_tab: *mut Object =
            msg_send![config_tab, initWithIdentifier: ns_string("config")];
        let _: () = msg_send![config_tab, setLabel: ns_string("Configuration")];

        let accessory: *mut Object = msg_send![class!(NSView), alloc];
        let accessory: *mut Object =
            msg_send![accessory, initWithFrame: ns_rect(0.0, 0.0, 420.0, 356.0)];

        add_label(accessory, "Machine", 0.0, 324.0, 140.0);
        let machine_popup = add_popup(
            accessory,
            &[MachineKind::BbcModelB.label()],
            0,
            150.0,
            320.0,
            250.0,
            false,
        );

        add_label(accessory, "OS ROM", 0.0, 292.0, 140.0);
        let os_rom_filename = initial
            .os_rom_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| initial.os_rom_path.display().to_string());
        let os_rom_label: *mut objc::runtime::Object = {
            let lbl: *mut objc::runtime::Object = msg_send![class!(NSTextField), alloc];
            let lbl: *mut objc::runtime::Object =
                msg_send![lbl, initWithFrame: ns_rect(150.0, 294.0, 180.0, 18.0)];
            let _: () = msg_send![lbl, setStringValue: ns_string(&os_rom_filename)];
            let _: () = msg_send![lbl, setBezeled: 0u8];
            let _: () = msg_send![lbl, setDrawsBackground: 0u8];
            let _: () = msg_send![lbl, setEditable: 0u8];
            let _: () = msg_send![lbl, setSelectable: 0u8];
            let _: () = msg_send![accessory, addSubview: lbl];
            lbl
        };
        let os_rom_button_target_class = os_rom_button_class();
        let os_rom_button_target: *mut objc::runtime::Object =
            msg_send![os_rom_button_target_class, alloc];
        let os_rom_button_target: *mut objc::runtime::Object =
            msg_send![os_rom_button_target, init];
        let os_rom_btn: *mut objc::runtime::Object = msg_send![class!(NSButton), alloc];
        let os_rom_btn: *mut objc::runtime::Object =
            msg_send![os_rom_btn, initWithFrame: ns_rect(336.0, 289.0, 70.0, 20.0)];
        let _: () = msg_send![os_rom_btn, setTitle: ns_string("Browse\u{2026}")];
        let _: () = msg_send![os_rom_btn, setBezelStyle: 1isize];
        let _: () = msg_send![os_rom_btn, setControlSize: 2isize];
        let _: () = msg_send![os_rom_btn, setTarget: os_rom_button_target];
        let _: () = msg_send![os_rom_btn, setAction: objc::sel!(browseClicked:)];
        let _: () = msg_send![accessory, addSubview: os_rom_btn];
        if let Ok(mut guard) = rom_bank_dialog::DIALOG_STATE.lock() {
            if let Some(ref mut state) = *guard {
                state.os_rom_label_ptr = os_rom_label as usize;
            }
        }

        add_label(accessory, "DFS chip", 0.0, 260.0, 140.0);
        let dfs_popup = add_popup(
            accessory,
            &[DfsChipKind::Wd1770.label()],
            0,
            150.0,
            256.0,
            250.0,
            false,
        );

        add_label(accessory, "Drives", 0.0, 224.0, 140.0);
        let drives_popup = add_popup(
            accessory,
            &[DriveConfig::Drive0Only.label()],
            0,
            150.0,
            220.0,
            250.0,
            false,
        );

        add_label(accessory, "Startup disc", 0.0, 188.0, 140.0);
        let startup_disc_items = ["None", "Insert default disc"];
        let startup_disc_popup = add_popup(
            accessory,
            &startup_disc_items,
            if initial.startup_disc.is_some() { 1 } else { 0 },
            150.0,
            184.0,
            250.0,
            true,
        );
        let disc_label = initial
            .startup_disc
            .as_deref()
            .map(file_name_label)
            .unwrap_or_else(|| "No disc inserted".to_string());
        add_label(accessory, &disc_label, 150.0, 160.0, 250.0);

        add_label(accessory, "Second processor", 0.0, 128.0, 140.0);
        let second_processor_items = [
            SecondProcessorKind::None.label(),
            SecondProcessorKind::Acorn6502.label(),
            SecondProcessorKind::AcornZ80.label(),
        ];
        let second_processor_popup = add_popup(
            accessory,
            &second_processor_items,
            match initial.second_processor {
                SecondProcessorKind::None => 0,
                SecondProcessorKind::Acorn6502 => 1,
                SecondProcessorKind::AcornZ80 => 2,
            },
            150.0,
            124.0,
            176.0,
            true,
        );
        let second_processor_rom_button_target_class = second_processor_rom_button_class();
        let second_processor_rom_button_target: *mut Object =
            msg_send![second_processor_rom_button_target_class, alloc];
        let second_processor_rom_button_target: *mut Object =
            msg_send![second_processor_rom_button_target, init];
        let second_processor_label = initial
            .second_processor_rom_path
            .as_deref()
            .map(file_name_label)
            .unwrap_or_else(|| "No Tube ROM selected".to_string());
        let second_processor_rom_label: *mut Object = msg_send![class!(NSTextField), alloc];
        let second_processor_rom_label: *mut Object = msg_send![
            second_processor_rom_label,
            initWithFrame: ns_rect(150.0, 100.0, 176.0, 20.0)
        ];
        let _: () = msg_send![
            second_processor_rom_label,
            setStringValue: ns_string(&second_processor_label)
        ];
        let _: () = msg_send![second_processor_rom_label, setBezeled: 0u8];
        let _: () = msg_send![second_processor_rom_label, setDrawsBackground: 0u8];
        let _: () = msg_send![second_processor_rom_label, setEditable: 0u8];
        let _: () = msg_send![second_processor_rom_label, setSelectable: 0u8];
        let _: () = msg_send![accessory, addSubview: second_processor_rom_label];
        let second_processor_rom_btn: *mut Object = msg_send![class!(NSButton), alloc];
        let second_processor_rom_btn: *mut Object = msg_send![
            second_processor_rom_btn,
            initWithFrame: ns_rect(336.0, 121.0, 70.0, 20.0)
        ];
        let _: () = msg_send![second_processor_rom_btn, setTitle: ns_string("Browse\u{2026}")];
        let _: () = msg_send![second_processor_rom_btn, setBezelStyle: 1isize];
        let _: () = msg_send![second_processor_rom_btn, setControlSize: 2isize];
        let _: () = msg_send![
            second_processor_rom_btn,
            setTarget: second_processor_rom_button_target
        ];
        let _: () = msg_send![
            second_processor_rom_btn,
            setAction: objc::sel!(browseClicked:)
        ];
        let _: () = msg_send![accessory, addSubview: second_processor_rom_btn];
        if let Ok(mut guard) = rom_bank_dialog::DIALOG_STATE.lock() {
            if let Some(ref mut state) = *guard {
                state.second_processor_rom_label_ptr = second_processor_rom_label as usize;
            }
        }

        let econet_checkbox = add_checkbox(
            accessory,
            "Econet present",
            initial.econet_enabled,
            0.0,
            68.0,
            200.0,
            false,
        );
        let rendering_checkbox = add_checkbox(
            accessory,
            "Rendering enabled",
            initial.runtime.rendering_enabled,
            220.0,
            68.0,
            180.0,
            true,
        );
        let throttle_checkbox = add_checkbox(
            accessory,
            "Real-time throttle",
            initial.runtime.throttle_enabled,
            220.0,
            42.0,
            180.0,
            true,
        );
        add_label(accessory, "Render FPS limit", 220.0, 18.0, 120.0);
        let fps_limit_field = add_text_input(
            accessory,
            &initial.runtime.fps_limit.to_string(),
            300.0,
            14.0,
            100.0,
        );
        add_label(
            accessory,
            "Drive selection and Econet wiring remain placeholders in the current emulator core.",
            0.0,
            0.0,
            410.0,
        );

        let _: () = msg_send![config_tab, setView: accessory];
        let _: () = msg_send![tab_view, addTabViewItem: config_tab];

        let rom_tab: *mut Object = msg_send![class!(NSTabViewItem), alloc];
        let rom_tab: *mut Object = msg_send![rom_tab, initWithIdentifier: ns_string("roms")];
        let _: () = msg_send![rom_tab, setLabel: ns_string("ROM Bank")];

        let rom_view: *mut Object = msg_send![class!(NSView), alloc];
        let rom_view: *mut Object =
            msg_send![rom_view, initWithFrame: ns_rect(0.0, 0.0, 480.0, 356.0)];

        add_label(rom_view, "Slot", 0.0, 334.0, 32.0);
        add_label(rom_view, "ROM Title", 36.0, 334.0, 148.0);
        add_label(rom_view, "File", 188.0, 334.0, 110.0);
        add_label(rom_view, "SRAM", 420.0, 334.0, 54.0);

        {
            let mut guard = rom_bank_dialog::DIALOG_STATE.lock().unwrap();
            *guard = Some(rom_bank_dialog::State::new(
                initial.paged_rom_slots.clone(),
                initial.sideways_ram_slots,
                Some(initial.os_rom_path.clone()),
                initial.second_processor_rom_path.clone(),
            ));
        }

        let button_target_class = rom_slot_button_class();
        let button_target: *mut Object = msg_send![button_target_class, alloc];
        let button_target: *mut Object = msg_send![button_target, init];

        let sram_target_class = rom_slot_sram_class();
        let sram_target: *mut Object = msg_send![sram_target_class, alloc];
        let sram_target: *mut Object = msg_send![sram_target, init];

        for n in (0u8..=15).rev() {
            let row_index = (15 - n) as f64;
            let y = 314.0 - row_index * 20.0;

            let slot_label: *mut Object = msg_send![class!(NSTextField), alloc];
            let slot_label: *mut Object =
                msg_send![slot_label, initWithFrame: ns_rect(0.0, y, 32.0, 18.0)];
            let _: () = msg_send![slot_label, setStringValue: ns_string(&format!("{:2}", n))];
            let _: () = msg_send![slot_label, setBezeled: 0u8];
            let _: () = msg_send![slot_label, setDrawsBackground: 0u8];
            let _: () = msg_send![slot_label, setEditable: 0u8];
            let _: () = msg_send![slot_label, setSelectable: 0u8];
            let _: () = msg_send![rom_view, addSubview: slot_label];

            let title_label: *mut Object = msg_send![class!(NSTextField), alloc];
            let title_label: *mut Object =
                msg_send![title_label, initWithFrame: ns_rect(36.0, y, 148.0, 18.0)];
            let initial_title = initial.paged_rom_slots[n as usize]
                .as_deref()
                .map(rom_title_from_file)
                .unwrap_or_default();
            let _: () = msg_send![title_label, setStringValue: ns_string(&initial_title)];
            let _: () = msg_send![title_label, setBezeled: 0u8];
            let _: () = msg_send![title_label, setDrawsBackground: 0u8];
            let _: () = msg_send![title_label, setEditable: 0u8];
            let _: () = msg_send![title_label, setSelectable: 0u8];
            let _: () = msg_send![rom_view, addSubview: title_label];

            let file_label: *mut Object = msg_send![class!(NSTextField), alloc];
            let file_label: *mut Object =
                msg_send![file_label, initWithFrame: ns_rect(188.0, y, 110.0, 18.0)];
            let initial_file = initial.paged_rom_slots[n as usize]
                .as_deref()
                .map(file_name_label)
                .unwrap_or_default();
            let _: () = msg_send![file_label, setStringValue: ns_string(&initial_file)];
            let _: () = msg_send![file_label, setBezeled: 0u8];
            let _: () = msg_send![file_label, setDrawsBackground: 0u8];
            let _: () = msg_send![file_label, setEditable: 0u8];
            let _: () = msg_send![file_label, setSelectable: 0u8];
            let _: () = msg_send![rom_view, addSubview: file_label];

            let btn: *mut Object = msg_send![class!(NSButton), alloc];
            let btn: *mut Object =
                msg_send![btn, initWithFrame: ns_rect(304.0, y - 1.0, 70.0, 20.0)];
            let _: () = msg_send![btn, setTitle: ns_string("Browse\u{2026}")];
            let _: () = msg_send![btn, setBezelStyle: 1isize];
            let _: () = msg_send![btn, setControlSize: 2isize];
            let _: () = msg_send![btn, setTag: n as isize];
            let _: () = msg_send![btn, setTarget: button_target];
            let _: () = msg_send![btn, setAction: objc::sel!(browseClicked:)];
            let _: () = msg_send![rom_view, addSubview: btn];

            let clear_btn: *mut Object = msg_send![class!(NSButton), alloc];
            let clear_btn: *mut Object =
                msg_send![clear_btn, initWithFrame: ns_rect(378.0, y - 1.0, 36.0, 20.0)];
            let _: () = msg_send![clear_btn, setTitle: ns_string("Clear")];
            let _: () = msg_send![clear_btn, setBezelStyle: 1isize];
            let _: () = msg_send![clear_btn, setControlSize: 2isize];
            let _: () = msg_send![clear_btn, setTag: n as isize];
            let _: () = msg_send![clear_btn, setTarget: button_target];
            let _: () = msg_send![clear_btn, setAction: objc::sel!(clearClicked:)];
            let _: () = msg_send![rom_view, addSubview: clear_btn];

            let sram_cb: *mut Object = msg_send![class!(NSButton), alloc];
            let sram_cb: *mut Object =
                msg_send![sram_cb, initWithFrame: ns_rect(420.0, y, 54.0, 18.0)];
            let _: () = msg_send![sram_cb, setButtonType: 3isize]; // NSButtonTypeSwitch
            let _: () = msg_send![sram_cb, setTitle: ns_string("SRAM")];
            let _: () = msg_send![sram_cb, setControlSize: 2isize];
            let initial_sram_state: isize = if initial.sideways_ram_slots[n as usize] {
                1
            } else {
                0
            };
            let _: () = msg_send![sram_cb, setState: initial_sram_state];
            let _: () = msg_send![sram_cb, setTag: n as isize];
            let _: () = msg_send![sram_cb, setTarget: sram_target];
            let _: () = msg_send![sram_cb, setAction: objc::sel!(sramClicked:)];
            let _: () = msg_send![rom_view, addSubview: sram_cb];

            if let Ok(mut guard) = rom_bank_dialog::DIALOG_STATE.lock() {
                if let Some(ref mut state) = *guard {
                    state.title_label_ptrs[n as usize] = title_label as usize;
                    state.file_label_ptrs[n as usize] = file_label as usize;
                    state.sram_checkbox_ptrs[n as usize] = sram_cb as usize;
                }
            }
        }

        let _: () = msg_send![rom_tab, setView: rom_view];
        let _: () = msg_send![tab_view, addTabViewItem: rom_tab];

        let _: () = msg_send![alert, setAccessoryView: tab_view];
        let response: isize = msg_send![alert, runModal];
        if response != 1000 {
            if let Ok(mut guard) = rom_bank_dialog::DIALOG_STATE.lock() {
                *guard = None;
            }
            return Ok(None);
        }

        let machine_index: isize = msg_send![machine_popup, indexOfSelectedItem];
        let _dfs_index: isize = msg_send![dfs_popup, indexOfSelectedItem];
        let _drives_index: isize = msg_send![drives_popup, indexOfSelectedItem];
        let startup_disc_index: isize = msg_send![startup_disc_popup, indexOfSelectedItem];
        let second_processor_index: isize = msg_send![second_processor_popup, indexOfSelectedItem];
        let econet_state: isize = msg_send![econet_checkbox, state];
        let rendering_state: isize = msg_send![rendering_checkbox, state];
        let throttle_state: isize = msg_send![throttle_checkbox, state];
        let fps_limit_value: *mut Object = msg_send![fps_limit_field, stringValue];
        let fps_limit_utf8: *const std::os::raw::c_char = msg_send![fps_limit_value, UTF8String];
        let fps_limit = if fps_limit_utf8.is_null() {
            initial.runtime.fps_limit
        } else {
            std::ffi::CStr::from_ptr(fps_limit_utf8)
                .to_str()
                .ok()
                .and_then(|s| s.trim().parse::<u32>().ok())
                .unwrap_or(initial.runtime.fps_limit)
        };

        let mut config = initial.clone();
        config.machine = match machine_index {
            _ => MachineKind::BbcModelB,
        };

        if let Ok(guard) = rom_bank_dialog::DIALOG_STATE.lock() {
            if let Some(ref state) = *guard {
                config.paged_rom_slots = state.paths.clone();
                config.sideways_ram_slots = state.sram_slots;
                if let Some(ref path) = state.os_rom_path {
                    config.os_rom_path = path.clone();
                }
                config.second_processor_rom_path = state.second_processor_rom_path.clone();
            }
        }
        if let Ok(mut guard) = rom_bank_dialog::DIALOG_STATE.lock() {
            *guard = None;
        }

        config.startup_disc = if startup_disc_index == 0 {
            None
        } else {
            initial.startup_disc.clone()
        };
        config.second_processor = match second_processor_index {
            1 => SecondProcessorKind::Acorn6502,
            2 => SecondProcessorKind::AcornZ80,
            _ => SecondProcessorKind::None,
        };
        config.econet_enabled = econet_state != 0;
        config.runtime.rendering_enabled = rendering_state != 0;
        config.runtime.throttle_enabled = throttle_state != 0;
        config.runtime.fps_limit = fps_limit;

        Ok(Some(config))
    }
}

pub fn show_asset_download_window(
    required_missing: &[MissingAsset],
    optional_downloads: &[RequiredAsset],
    error_message: Option<&str>,
) -> Result<Option<Vec<RequiredAsset>>> {
    use objc::runtime::Object;
    use objc::{class, msg_send, sel, sel_impl};

    unsafe {
        let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
        let _: () = msg_send![app, finishLaunching];
        let _: () = msg_send![app, activateIgnoringOtherApps: 1u8];

        let required_assets = required_missing
            .iter()
            .map(|missing| missing.required)
            .collect::<Vec<_>>();
        let optional_assets = optional_downloads.to_vec();
        {
            let mut guard = asset_download_dialog::DIALOG_STATE.lock().unwrap();
            *guard = Some(asset_download_dialog::State::new(
                required_assets,
                optional_assets,
            ));
        }

        let width = 500.0;
        let mut content_height = 148.0 + required_missing.len() as f64 * 22.0;
        if !optional_downloads.is_empty() {
            content_height += 34.0 + optional_downloads.len() as f64 * 28.0;
        }
        if error_message.is_some() {
            content_height += 52.0;
        }
        let window_height = content_height.max(320.0);

        let window: *mut Object = msg_send![class!(NSWindow), alloc];
        let window: *mut Object = msg_send![
            window,
            initWithContentRect: ns_rect(0.0, 0.0, width, window_height)
            styleMask: 1usize
            backing: 2usize
            defer: 0u8
        ];
        let _: () = msg_send![window, setTitle: ns_string("Acorn Proton Setup")];
        let _: () = msg_send![window, center];

        let content_view: *mut Object = msg_send![window, contentView];
        let mut y = window_height - 36.0;

        add_label(
            content_view,
            "Proton needs a few files before first launch.",
            24.0,
            y,
            420.0,
        );
        y -= 30.0;
        add_wrapped_label(
            content_view,
            "Required ROMs will be downloaded now. You can include a few optional items at the same time.",
            24.0,
            y - 24.0,
            452.0,
            40.0,
            false,
        );
        y -= 62.0;

        add_label(content_view, "Required downloads", 24.0, y, 200.0);
        y -= 26.0;
        for missing in required_missing {
            add_label(content_view, missing.required.display_name, 40.0, y, 400.0);
            y -= 22.0;
        }

        if !optional_downloads.is_empty() {
            y -= 10.0;
            add_label(content_view, "Optional downloads", 24.0, y, 200.0);
            y -= 28.0;
            for asset in optional_downloads {
                let checkbox = add_checkbox(
                    content_view,
                    asset.display_name,
                    true,
                    24.0,
                    y - 3.0,
                    430.0,
                    true,
                );
                if let Ok(mut guard) = asset_download_dialog::DIALOG_STATE.lock() {
                    if let Some(ref mut state) = *guard {
                        state.checkbox_ptrs.push(checkbox as usize);
                    }
                }
                y -= 28.0;
            }
        }

        if let Some(error_message) = error_message {
            y -= 6.0;
            add_wrapped_label(
                content_view,
                error_message,
                24.0,
                y - 24.0,
                452.0,
                40.0,
                true,
            );
        }

        let target_class = asset_download_button_class();
        let target: *mut Object = msg_send![target_class, alloc];
        let target: *mut Object = msg_send![target, init];
        let _cancel = add_action_button(
            content_view,
            "Cancel",
            width - 196.0,
            18.0,
            84.0,
            target,
            objc::sel!(cancelClicked:),
            Some("\u{1b}"),
        );
        let download_button = add_action_button(
            content_view,
            "Download",
            width - 102.0,
            18.0,
            84.0,
            target,
            objc::sel!(downloadClicked:),
            Some("\r"),
        );
        let _: () = msg_send![window, makeFirstResponder: download_button];
        let _: () = msg_send![window, makeKeyAndOrderFront: std::ptr::null_mut::<Object>()];

        let _: isize = msg_send![app, runModalForWindow: window];
        let _: () = msg_send![window, orderOut: std::ptr::null_mut::<Object>()];

        let result = if let Ok(mut guard) = asset_download_dialog::DIALOG_STATE.lock() {
            guard.take().and_then(|state| state.result).unwrap_or(None)
        } else {
            None
        };
        Ok(result)
    }
}

pub fn set_dock_icon() {
    use objc::runtime::Object;
    use objc::{class, msg_send, sel, sel_impl};
    let icon_bytes = include_bytes!("../../assets/images/proton.png");
    unsafe {
        let ns_data: *mut Object = msg_send![
            class!(NSData),
            dataWithBytes: icon_bytes.as_ptr() as *const std::ffi::c_void
            length: icon_bytes.len()
        ];
        let ns_image: *mut Object = msg_send![class!(NSImage), alloc];
        let ns_image: *mut Object = msg_send![ns_image, initWithData: ns_data];
        let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
        let _: () = msg_send![app, setApplicationIconImage: ns_image];
    }
}

pub struct MacMenu {
    _menu: muda::Menu,
}

pub fn install_macos_menu() -> Result<MacMenu> {
    use muda::{
        Menu, MenuItem, PredefinedMenuItem, Submenu,
        accelerator::{Accelerator, Code, Modifiers},
    };

    let menu = Menu::new();

    let app_menu = Submenu::new("App", true);
    menu.append(&app_menu)?;
    app_menu.append_items(&[
        &PredefinedMenuItem::about(None, None),
        &PredefinedMenuItem::separator(),
        &PredefinedMenuItem::services(None),
        &PredefinedMenuItem::separator(),
        &PredefinedMenuItem::hide(None),
        &PredefinedMenuItem::hide_others(None),
        &PredefinedMenuItem::show_all(None),
        &PredefinedMenuItem::separator(),
        &PredefinedMenuItem::quit(None),
    ])?;

    let file_menu = Submenu::new("File", true);
    let view_menu = Submenu::new("View", true);
    let machine_menu = Submenu::new("Machine", true);
    menu.append_items(&[&file_menu, &view_menu, &machine_menu])?;

    let file_open_disc = MenuItem::with_id(
        "open_disc",
        "Open Disc...",
        true,
        Some(Accelerator::new(Some(Modifiers::META), Code::KeyO)),
    );
    let file_open_tape = MenuItem::with_id(
        "open_tape",
        "Open Tape...",
        true,
        Some(Accelerator::new(
            Some(Modifiers::META | Modifiers::SHIFT),
            Code::KeyT,
        )),
    );
    let file_new_machine = MenuItem::with_id(
        "new_machine",
        "New...",
        true,
        Some(Accelerator::new(Some(Modifiers::META), Code::KeyN)),
    );
    let file_eject_disc = MenuItem::with_id(
        "eject_disc",
        "Eject Disc",
        true,
        Some(Accelerator::new(Some(Modifiers::META), Code::KeyE)),
    );
    let file_load_rom = MenuItem::with_id(
        "load_rom",
        "Load ROM...",
        true,
        Some(Accelerator::new(
            Some(Modifiers::META | Modifiers::SHIFT),
            Code::KeyO,
        )),
    );
    let file_paste = MenuItem::with_id(
        "paste",
        "Paste",
        true,
        Some(Accelerator::new(Some(Modifiers::META), Code::KeyV)),
    );
    file_menu.append_items(&[
        &file_new_machine,
        &PredefinedMenuItem::separator(),
        &file_open_disc,
        &file_open_tape,
        &file_eject_disc,
        &file_load_rom,
        &file_paste,
    ])?;

    let view_debug = MenuItem::with_id(
        "toggle_debug_window",
        "Debug Window",
        true,
        Some(Accelerator::new(Some(Modifiers::META), Code::KeyD)),
    );
    let view_capture_trace = MenuItem::with_id(
        "capture_trace",
        "Capture Trace",
        true,
        Some(Accelerator::new(Some(Modifiers::META), Code::KeyT)),
    );
    let view_crt_blur = MenuItem::with_id(
        "toggle_crt_blur",
        "CRT Blur",
        true,
        Some(Accelerator::new(Some(Modifiers::META), Code::KeyL)),
    );
    view_menu.append(&view_debug)?;
    view_menu.append(&view_capture_trace)?;
    view_menu.append(&view_crt_blur)?;

    let machine_break = MenuItem::with_id(
        "hard_break",
        "Hard Break",
        true,
        Some(Accelerator::new(Some(Modifiers::META), Code::KeyB)),
    );
    let machine_toggle_rendering = MenuItem::with_id(
        "toggle_rendering",
        "Toggle Rendering",
        true,
        Some(Accelerator::new(Some(Modifiers::META), Code::KeyR)),
    );
    let machine_toggle_throttle = MenuItem::with_id(
        "toggle_throttle",
        "Toggle Real-Time Throttle",
        true,
        Some(Accelerator::new(Some(Modifiers::META), Code::KeyY)),
    );
    let machine_slot_up = MenuItem::with_id(
        "rom_slot_up",
        "Next ROM Slot",
        true,
        Some(Accelerator::new(Some(Modifiers::META), Code::Equal)),
    );
    let machine_slot_down = MenuItem::with_id(
        "rom_slot_down",
        "Previous ROM Slot",
        true,
        Some(Accelerator::new(Some(Modifiers::META), Code::Minus)),
    );
    machine_menu.append_items(&[
        &machine_break,
        &machine_toggle_rendering,
        &machine_toggle_throttle,
        &machine_slot_up,
        &machine_slot_down,
    ])?;
    menu.init_for_nsapp();

    Ok(MacMenu { _menu: menu })
}
