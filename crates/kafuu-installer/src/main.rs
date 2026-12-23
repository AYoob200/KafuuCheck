#![cfg_attr(windows, windows_subsystem = "windows")]

mod install;

#[cfg(not(windows))]
fn main() {
    eprintln!("kafuucheck-setup is a Windows GUI installer.");
}

#[cfg(windows)]
fn main() {
    win_gui::run();
}

#[cfg(windows)]
mod win_gui {
    use crate::install::win::{
        detect_installed_dir, launch_studio_for_folder, perform_install, perform_uninstall,
        to_wide_null,
    };
    use crate::install::{default_install_dir, InstallOptions, APP_VERSION};
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        CreateFontW, CreateSolidBrush, DeleteObject, FillRect, GetStockObject, SetBkColor,
        SetBkMode, SetTextColor, CLEARTYPE_QUALITY, DEFAULT_CHARSET, DEFAULT_GUI_FONT, HBRUSH, HDC,
        HFONT, OUT_DEFAULT_PRECIS, TRANSPARENT,
    };
    use windows_sys::Win32::System::Com::{
        CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Controls::{
        InitCommonControlsEx, ICC_PROGRESS_CLASS, ICC_STANDARD_CLASSES, INITCOMMONCONTROLSEX,
        PBM_SETPOS, PBM_SETRANGE, PROGRESS_CLASSW,
    };
    use windows_sys::Win32::UI::HiDpi::{
        SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
    use windows_sys::Win32::UI::Shell::{
        SHBrowseForFolderW, SHGetPathFromIDListW, BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS,
        BROWSEINFOW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect,
        GetMessageW, GetSystemMetrics, GetWindowTextLengthW, GetWindowTextW, LoadCursorW,
        LoadIconW, MessageBoxW, PostQuitMessage, RegisterClassExW, SendMessageW, SetWindowTextW,
        ShowWindow, TranslateMessage, BM_GETCHECK, BM_SETCHECK, BS_AUTOCHECKBOX, BS_DEFPUSHBUTTON,
        BS_PUSHBUTTON, CS_HREDRAW, CS_VREDRAW, ES_AUTOHSCROLL, IDC_ARROW, IDYES, MB_ICONERROR,
        MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_YESNO, MSG, SM_CXSCREEN, SM_CYSCREEN,
        SW_SHOW, WM_CLOSE, WM_COMMAND, WM_CTLCOLORSTATIC, WM_DESTROY, WM_PAINT, WM_SETFONT,
        WNDCLASSEXW, WS_BORDER, WS_CAPTION, WS_CHILD, WS_MINIMIZEBOX, WS_SYSMENU, WS_TABSTOP,
        WS_VISIBLE,
    };

    const SS_LEFT: u32 = 0x0000_0000;
    const SS_ICON: u32 = 0x0000_0003;

    const ID_EDIT_PATH: i32 = 101;
    const ID_BTN_BROWSE: i32 = 102;
    const ID_CHK_PATH: i32 = 103;
    const ID_CHK_CONTEXT: i32 = 104;
    const ID_CHK_STARTMENU: i32 = 105;
    const ID_CHK_DESKTOP: i32 = 106;
    const ID_BTN_INSTALL: i32 = 107;
    const ID_BTN_CANCEL: i32 = 108;
    const ID_BTN_LAUNCH: i32 = 109;
    const ID_PROGRESS: i32 = 110;
    const ID_LBL_STATUS: i32 = 111;

    const BST_CHECKED: usize = 1;
    const BST_UNCHECKED: usize = 0;

    const WIN_W: i32 = 580;
    const WIN_H: i32 = 460;
    const HEADER_H: i32 = 92;

    const COLOR_HEADER_BG: COLORREF = 0x002B_1B14; // Deep slate-navy (#141B2B in BGR)
    const COLOR_BODY_BG: COLORREF = 0x00FA_F8F6; // Crisp off-white (#F6F8FA in BGR)
    const COLOR_WHITE: COLORREF = 0x00FF_FFFF;
    const COLOR_SUBTITLE: COLORREF = 0x00D8_C8B8;
    const COLOR_TEXT_DARK: COLORREF = 0x0028_201A;
    const COLOR_TEXT_MUTED: COLORREF = 0x0075_6A60;

    struct GuiState {
        edit_path: HWND,
        btn_browse: HWND,
        chk_path: HWND,
        chk_context: HWND,
        chk_startmenu: HWND,
        chk_desktop: HWND,
        btn_install: HWND,
        btn_cancel: HWND,
        btn_launch: HWND,
        progress: HWND,
        lbl_status: HWND,
        lbl_header_title: HWND,
        lbl_header_sub: HWND,
        lbl_footer_hint: HWND,
        font_title: HFONT,
        font_sub: HFONT,
        font_bold: HFONT,
        font_body: HFONT,
        brush_header: HBRUSH,
        brush_body: HBRUSH,
        installed_dir: Option<PathBuf>,
        is_installed: bool,
    }

    thread_local! {
        static GUI_STATE: RefCell<Option<GuiState>> = const { RefCell::new(None) };
    }

    pub fn run() {
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let _ = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);

            let icc = INITCOMMONCONTROLSEX {
                dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
                dwICC: ICC_STANDARD_CLASSES | ICC_PROGRESS_CLASS,
            };
            InitCommonControlsEx(&icc);
        }

        let args: Vec<String> = std::env::args().skip(1).collect();
        if args.iter().any(|a| a.eq_ignore_ascii_case("--uninstall")) {
            run_uninstall_flow();
            unsafe { CoUninitialize() };
            return;
        }

        if args.iter().any(|a| a.eq_ignore_ascii_case("--launch")) {
            run_studio_launcher_flow();
            unsafe { CoUninitialize() };
            return;
        }

        run_installer_window();
        unsafe { CoUninitialize() };
    }

    fn run_studio_launcher_flow() {
        let install_dir = detect_installed_dir()
            .or_else(|| {
                std::env::current_exe()
                    .ok()
                    .and_then(|p| p.parent().map(PathBuf::from))
            })
            .unwrap_or_else(default_install_dir);

        if let Some(workspace) = browse_for_folder(
            null_mut(),
            "Select your C# / ASP.NET Core or TypeScript / NestJS project folder to open in KafuuCheck Studio:",
        ) {
            if let Err(err) = launch_studio_for_folder(&install_dir, &workspace) {
                show_message(null_mut(), "KafuuCheck Studio", &err, MB_OK | MB_ICONERROR);
            }
        }
    }

    fn run_uninstall_flow() {
        let install_dir = detect_installed_dir()
            .or_else(|| {
                std::env::current_exe()
                    .ok()
                    .and_then(|p| p.parent().map(PathBuf::from))
            })
            .unwrap_or_else(default_install_dir);

        let prompt = format!(
            "Are you sure you want to uninstall KafuuCheck v{APP_VERSION}?\n\n\
             This will remove:\n\
             • Installed binaries from {}\n\
             • User PATH entry\n\
             • Explorer right-click menu ('Open in KafuuCheck Studio')\n\
             • Desktop & Start Menu shortcuts",
            install_dir.display()
        );

        let choice = show_message(
            null_mut(),
            "Uninstall KafuuCheck",
            &prompt,
            MB_YESNO | MB_ICONQUESTION,
        );
        if choice != IDYES {
            return;
        }

        match perform_uninstall(&install_dir, |_, _| {}) {
            Ok(()) => {
                show_message(
                    null_mut(),
                    "Uninstall KafuuCheck",
                    "KafuuCheck has been successfully uninstalled.",
                    MB_OK | MB_ICONINFORMATION,
                );
            }
            Err(err) => {
                show_message(null_mut(), "Uninstall Failed", &err, MB_OK | MB_ICONERROR);
            }
        }
    }

    fn run_installer_window() {
        unsafe {
            let hinstance = GetModuleHandleW(null());
            let class_name = to_wide_null("KafuuCheckSetupWindow");
            let app_icon = LoadIconW(hinstance, 1 as *const u16);

            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinstance,
                hIcon: app_icon,
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                hbrBackground: CreateSolidBrush(COLOR_BODY_BG),
                lpszMenuName: null(),
                lpszClassName: class_name.as_ptr(),
                hIconSm: app_icon,
            };

            if RegisterClassExW(&wc) == 0 {
                return;
            }

            let screen_w = GetSystemMetrics(SM_CXSCREEN);
            let screen_h = GetSystemMetrics(SM_CYSCREEN);
            let x = ((screen_w - WIN_W) / 2).max(40);
            let y = ((screen_h - WIN_H) / 2).max(40);

            let title = to_wide_null(&format!("KafuuCheck v{APP_VERSION} Setup"));
            let hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                title.as_ptr(),
                WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
                x,
                y,
                WIN_W,
                WIN_H,
                null_mut(),
                null_mut(),
                hinstance,
                null(),
            );

            if hwnd.is_null() {
                return;
            }

            build_controls(hwnd, hinstance, app_icon);
            ShowWindow(hwnd, SW_SHOW);

            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    unsafe fn make_font(height: i32, weight: i32) -> HFONT {
        let face = to_wide_null("Segoe UI");
        let f = CreateFontW(
            height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            0,
            CLEARTYPE_QUALITY as u32,
            0,
            face.as_ptr(),
        );
        if f.is_null() {
            GetStockObject(DEFAULT_GUI_FONT) as HFONT
        } else {
            f
        }
    }

    unsafe fn set_font(hwnd: HWND, font: HFONT) {
        SendMessageW(hwnd, WM_SETFONT, font as WPARAM, 1 as LPARAM);
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn create_ctrl(
        class: &str,
        text: &str,
        style: u32,
        ex_style: u32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        parent: HWND,
        id: i32,
        hinstance: windows_sys::Win32::Foundation::HINSTANCE,
        font: HFONT,
    ) -> HWND {
        let cls_w = to_wide_null(class);
        let txt_w = to_wide_null(text);
        let ctrl = CreateWindowExW(
            ex_style,
            cls_w.as_ptr(),
            txt_w.as_ptr(),
            style,
            x,
            y,
            w,
            h,
            parent,
            id as isize as *mut _,
            hinstance,
            null(),
        );
        if !ctrl.is_null() && !font.is_null() {
            set_font(ctrl, font);
        }
        ctrl
    }

    unsafe fn build_controls(
        hwnd: HWND,
        hinstance: windows_sys::Win32::Foundation::HINSTANCE,
        app_icon: windows_sys::Win32::UI::WindowsAndMessaging::HICON,
    ) {
        let font_title = make_font(-22, 700);
        let font_sub = make_font(-14, 400);
        let font_bold = make_font(-14, 600);
        let font_body = make_font(-14, 400);
        let brush_header = CreateSolidBrush(COLOR_HEADER_BG);
        let brush_body = CreateSolidBrush(COLOR_BODY_BG);

        let defaults = InstallOptions::default_per_user();
        let initial_dir = detect_installed_dir()
            .unwrap_or(defaults.install_dir)
            .to_string_lossy()
            .to_string();

        // Header icon
        if !app_icon.is_null() {
            let icon_ctrl = create_ctrl(
                "STATIC",
                "",
                WS_CHILD | WS_VISIBLE | SS_ICON,
                0,
                22,
                22,
                48,
                48,
                hwnd,
                0,
                hinstance,
                null_mut(),
            );
            SendMessageW(
                icon_ctrl,
                0x0170, /* STM_SETICON */
                app_icon as WPARAM,
                0,
            );
        }

        let lbl_header_title = create_ctrl(
            "STATIC",
            &format!("KafuuCheck Setup  v{APP_VERSION}"),
            WS_CHILD | WS_VISIBLE | SS_LEFT,
            0,
            82,
            20,
            460,
            30,
            hwnd,
            0,
            hinstance,
            font_title,
        );

        let lbl_header_sub = create_ctrl(
            "STATIC",
            "Zero-Injection API & Data-Flow Studio — Per-User Windows Installer",
            WS_CHILD | WS_VISIBLE | SS_LEFT,
            0,
            82,
            52,
            470,
            22,
            hwnd,
            0,
            hinstance,
            font_sub,
        );

        // Destination folder
        let _lbl_dest = create_ctrl(
            "STATIC",
            "Installation Folder (no administrator rights required):",
            WS_CHILD | WS_VISIBLE | SS_LEFT,
            0,
            24,
            112,
            520,
            20,
            hwnd,
            0,
            hinstance,
            font_bold,
        );

        let edit_path = create_ctrl(
            "EDIT",
            &initial_dir,
            WS_CHILD | WS_VISIBLE | WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL as u32,
            0,
            24,
            138,
            434,
            28,
            hwnd,
            ID_EDIT_PATH,
            hinstance,
            font_body,
        );

        let btn_browse = create_ctrl(
            "BUTTON",
            "Browse...",
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON as u32,
            0,
            466,
            138,
            82,
            28,
            hwnd,
            ID_BTN_BROWSE,
            hinstance,
            font_body,
        );

        // Options section
        let _lbl_opts = create_ctrl(
            "STATIC",
            "Installation Options:",
            WS_CHILD | WS_VISIBLE | SS_LEFT,
            0,
            24,
            182,
            520,
            20,
            hwnd,
            0,
            hinstance,
            font_bold,
        );

        let chk_path = create_ctrl(
            "BUTTON",
            "Add 'kafuu' and 'kafuucheck' to User PATH (run from any Terminal / VS Code)",
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_AUTOCHECKBOX as u32,
            0,
            28,
            208,
            520,
            24,
            hwnd,
            ID_CHK_PATH,
            hinstance,
            font_body,
        );
        SendMessageW(chk_path, BM_SETCHECK, BST_CHECKED, 0);

        let chk_context = create_ctrl(
            "BUTTON",
            "Add 'Open in KafuuCheck Studio' to folder right-click menu (Explorer)",
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_AUTOCHECKBOX as u32,
            0,
            28,
            236,
            520,
            24,
            hwnd,
            ID_CHK_CONTEXT,
            hinstance,
            font_body,
        );
        SendMessageW(chk_context, BM_SETCHECK, BST_CHECKED, 0);

        let chk_startmenu = create_ctrl(
            "BUTTON",
            "Create Start Menu shortcuts (KafuuCheck Studio + Uninstaller)",
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_AUTOCHECKBOX as u32,
            0,
            28,
            264,
            520,
            24,
            hwnd,
            ID_CHK_STARTMENU,
            hinstance,
            font_body,
        );
        SendMessageW(chk_startmenu, BM_SETCHECK, BST_CHECKED, 0);

        let chk_desktop = create_ctrl(
            "BUTTON",
            "Create Desktop shortcut for KafuuCheck Studio",
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_AUTOCHECKBOX as u32,
            0,
            28,
            292,
            520,
            24,
            hwnd,
            ID_CHK_DESKTOP,
            hinstance,
            font_body,
        );
        SendMessageW(chk_desktop, BM_SETCHECK, BST_CHECKED, 0);

        // Progress bar & status
        let progress = create_ctrl(
            &wide_to_string(PROGRESS_CLASSW),
            "",
            WS_CHILD | WS_VISIBLE,
            0,
            24,
            330,
            524,
            18,
            hwnd,
            ID_PROGRESS,
            hinstance,
            null_mut(),
        );
        SendMessageW(progress, PBM_SETRANGE, 0, ((100usize) << 16) as LPARAM);
        SendMessageW(progress, PBM_SETPOS, 0, 0);

        let lbl_status = create_ctrl(
            "STATIC",
            "Ready to install KafuuCheck for the current Windows user.",
            WS_CHILD | WS_VISIBLE | SS_LEFT,
            0,
            24,
            354,
            524,
            20,
            hwnd,
            ID_LBL_STATUS,
            hinstance,
            font_body,
        );

        let lbl_footer_hint = create_ctrl(
            "STATIC",
            "Uninstall anytime via Windows Settings → Installed Apps.",
            WS_CHILD | WS_VISIBLE | SS_LEFT,
            0,
            24,
            394,
            270,
            20,
            hwnd,
            0,
            hinstance,
            font_sub,
        );

        // Action buttons
        let btn_launch = create_ctrl(
            "BUTTON",
            "Launch Studio...",
            WS_CHILD | WS_TABSTOP | BS_PUSHBUTTON as u32,
            0,
            302,
            384,
            122,
            32,
            hwnd,
            ID_BTN_LAUNCH,
            hinstance,
            font_body,
        );

        let btn_install = create_ctrl(
            "BUTTON",
            "Install",
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_DEFPUSHBUTTON as u32,
            0,
            344,
            384,
            98,
            32,
            hwnd,
            ID_BTN_INSTALL,
            hinstance,
            font_bold,
        );

        let btn_cancel = create_ctrl(
            "BUTTON",
            "Cancel",
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON as u32,
            0,
            450,
            384,
            98,
            32,
            hwnd,
            ID_BTN_CANCEL,
            hinstance,
            font_body,
        );

        GUI_STATE.with(|cell| {
            *cell.borrow_mut() = Some(GuiState {
                edit_path,
                btn_browse,
                chk_path,
                chk_context,
                chk_startmenu,
                chk_desktop,
                btn_install,
                btn_cancel,
                btn_launch,
                progress,
                lbl_status,
                lbl_header_title,
                lbl_header_sub,
                lbl_footer_hint,
                font_title,
                font_sub,
                font_bold,
                font_body,
                brush_header,
                brush_body,
                installed_dir: None,
                is_installed: false,
            });
        });
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_PAINT => {
                let mut ps = std::mem::zeroed();
                let hdc = windows_sys::Win32::Graphics::Gdi::BeginPaint(hwnd, &mut ps);
                let mut rc: RECT = std::mem::zeroed();
                GetClientRect(hwnd, &mut rc);

                GUI_STATE.with(|cell| {
                    if let Some(st) = cell.borrow().as_ref() {
                        let header_rc = RECT {
                            left: 0,
                            top: 0,
                            right: rc.right,
                            bottom: HEADER_H,
                        };
                        let body_rc = RECT {
                            left: 0,
                            top: HEADER_H,
                            right: rc.right,
                            bottom: rc.bottom,
                        };
                        FillRect(hdc, &header_rc, st.brush_header);
                        FillRect(hdc, &body_rc, st.brush_body);
                    }
                });

                windows_sys::Win32::Graphics::Gdi::EndPaint(hwnd, &ps);
                0
            }
            WM_CTLCOLORSTATIC => {
                let hdc = wparam as HDC;
                let ctrl = lparam as HWND;
                let mut handled_brush: HBRUSH = null_mut();
                GUI_STATE.with(|cell| {
                    if let Some(st) = cell.borrow().as_ref() {
                        if ctrl == st.lbl_header_title {
                            SetTextColor(hdc, COLOR_WHITE);
                            SetBkColor(hdc, COLOR_HEADER_BG);
                            SetBkMode(hdc, TRANSPARENT as i32);
                            handled_brush = st.brush_header;
                        } else if ctrl == st.lbl_header_sub {
                            SetTextColor(hdc, COLOR_SUBTITLE);
                            SetBkColor(hdc, COLOR_HEADER_BG);
                            SetBkMode(hdc, TRANSPARENT as i32);
                            handled_brush = st.brush_header;
                        } else if ctrl == st.lbl_footer_hint || ctrl == st.lbl_status {
                            SetTextColor(hdc, COLOR_TEXT_MUTED);
                            SetBkColor(hdc, COLOR_BODY_BG);
                            handled_brush = st.brush_body;
                        } else {
                            SetTextColor(hdc, COLOR_TEXT_DARK);
                            SetBkColor(hdc, COLOR_BODY_BG);
                            handled_brush = st.brush_body;
                        }
                    }
                });
                if !handled_brush.is_null() {
                    return handled_brush as LRESULT;
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_COMMAND => {
                let ctrl_id = (wparam & 0xFFFF) as i32;
                match ctrl_id {
                    ID_BTN_BROWSE => handle_browse(hwnd),
                    ID_BTN_INSTALL => handle_install(hwnd),
                    ID_BTN_LAUNCH => handle_launch(hwnd),
                    ID_BTN_CANCEL => {
                        DestroyWindow(hwnd);
                    }
                    _ => {}
                }
                0
            }
            WM_CLOSE => {
                DestroyWindow(hwnd);
                0
            }
            WM_DESTROY => {
                GUI_STATE.with(|cell| {
                    if let Some(st) = cell.borrow_mut().take() {
                        DeleteObject(st.font_title);
                        DeleteObject(st.font_sub);
                        DeleteObject(st.font_bold);
                        DeleteObject(st.font_body);
                        DeleteObject(st.brush_header);
                        DeleteObject(st.brush_body);
                    }
                });
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    unsafe fn handle_browse(hwnd: HWND) {
        if let Some(selected) =
            browse_for_folder(hwnd, "Choose installation folder for KafuuCheck:")
        {
            let final_dir = if selected
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("KafuuCheck"))
            {
                selected
            } else {
                selected.join("KafuuCheck")
            };

            GUI_STATE.with(|cell| {
                if let Some(st) = cell.borrow().as_ref() {
                    let wide = to_wide_null(&final_dir.to_string_lossy());
                    SetWindowTextW(st.edit_path, wide.as_ptr());
                }
            });
        }
    }

    unsafe fn handle_install(hwnd: HWND) {
        let opts = GUI_STATE.with(|cell| {
            let borrow = cell.borrow();
            let st = borrow.as_ref()?;
            if st.is_installed {
                return None;
            }
            let dir_text = get_window_text(st.edit_path);
            let dir = if dir_text.trim().is_empty() {
                default_install_dir()
            } else {
                PathBuf::from(dir_text.trim())
            };
            Some(InstallOptions {
                install_dir: dir,
                add_to_path: is_checked(st.chk_path),
                add_context_menu: is_checked(st.chk_context),
                create_start_menu: is_checked(st.chk_startmenu),
                create_desktop_shortcut: is_checked(st.chk_desktop),
            })
        });

        let Some(opts) = opts else {
            DestroyWindow(hwnd);
            return;
        };

        set_controls_enabled(false);

        let result = perform_install(&opts, |pct, status| {
            GUI_STATE.with(|cell| {
                if let Some(st) = cell.borrow().as_ref() {
                    SendMessageW(st.progress, PBM_SETPOS, pct as WPARAM, 0);
                    let w = to_wide_null(status);
                    SetWindowTextW(st.lbl_status, w.as_ptr());
                }
            });
        });

        match result {
            Ok(()) => {
                GUI_STATE.with(|cell| {
                    if let Some(st) = cell.borrow_mut().as_mut() {
                        st.is_installed = true;
                        st.installed_dir = Some(opts.install_dir.clone());
                        ShowWindow(st.btn_install, 0 /* SW_HIDE */);
                        ShowWindow(st.btn_launch, SW_SHOW);
                        EnableWindow(st.btn_launch, 1);
                        let close_txt = to_wide_null("Finish");
                        SetWindowTextW(st.btn_cancel, close_txt.as_ptr());
                        EnableWindow(st.btn_cancel, 1);
                    }
                });
                let done_msg = format!(
                    "KafuuCheck v{APP_VERSION} has been installed to:\n{}\n\n\
                     • Right-click any project folder → 'Open in KafuuCheck Studio'\n\
                     • Or open a new Terminal and run: kafuu serve --workspace .",
                    opts.install_dir.display()
                );
                show_message(
                    hwnd,
                    "Installation Complete",
                    &done_msg,
                    MB_OK | MB_ICONINFORMATION,
                );
            }
            Err(err) => {
                set_controls_enabled(true);
                GUI_STATE.with(|cell| {
                    if let Some(st) = cell.borrow().as_ref() {
                        SendMessageW(st.progress, PBM_SETPOS, 0, 0);
                        let w = to_wide_null("Installation failed. See error message.");
                        SetWindowTextW(st.lbl_status, w.as_ptr());
                    }
                });
                show_message(hwnd, "Installation Error", &err, MB_OK | MB_ICONERROR);
            }
        }
    }

    unsafe fn handle_launch(hwnd: HWND) {
        let install_dir = GUI_STATE.with(|cell| {
            cell.borrow()
                .as_ref()
                .and_then(|st| st.installed_dir.clone())
        });
        let Some(install_dir) = install_dir else {
            return;
        };

        if let Some(workspace) = browse_for_folder(
            hwnd,
            "Select a backend project folder to open in KafuuCheck Studio:",
        ) {
            if let Err(err) = launch_studio_for_folder(&install_dir, &workspace) {
                show_message(hwnd, "Launch Failed", &err, MB_OK | MB_ICONERROR);
            } else {
                DestroyWindow(hwnd);
            }
        }
    }

    unsafe fn set_controls_enabled(enabled: bool) {
        let flag = i32::from(enabled);
        GUI_STATE.with(|cell| {
            if let Some(st) = cell.borrow().as_ref() {
                EnableWindow(st.edit_path, flag);
                EnableWindow(st.btn_browse, flag);
                EnableWindow(st.chk_path, flag);
                EnableWindow(st.chk_context, flag);
                EnableWindow(st.chk_startmenu, flag);
                EnableWindow(st.chk_desktop, flag);
                EnableWindow(st.btn_install, flag);
                EnableWindow(st.btn_cancel, flag);
            }
        });
    }

    unsafe fn is_checked(hwnd: HWND) -> bool {
        SendMessageW(hwnd, BM_GETCHECK, 0, 0) as usize != BST_UNCHECKED
    }

    unsafe fn get_window_text(hwnd: HWND) -> String {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf: Vec<u16> = vec![0; (len + 1) as usize];
        let copied = GetWindowTextW(hwnd, buf.as_mut_ptr(), len + 1);
        String::from_utf16_lossy(&buf[..copied.max(0) as usize])
    }

    unsafe fn wide_to_string(ptr: *const u16) -> String {
        if ptr.is_null() {
            return String::new();
        }
        let mut len = 0usize;
        while *ptr.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
    }

    fn show_message(owner: HWND, title: &str, text: &str, flags: u32) -> i32 {
        let t_w = to_wide_null(title);
        let m_w = to_wide_null(text);
        unsafe { MessageBoxW(owner, m_w.as_ptr(), t_w.as_ptr(), flags) }
    }

    fn browse_for_folder(owner: HWND, prompt: &str) -> Option<PathBuf> {
        let title_w = to_wide_null(prompt);
        let mut display_name = [0u16; 260];
        let mut bi: BROWSEINFOW = unsafe { std::mem::zeroed() };
        bi.hwndOwner = owner;
        bi.pszDisplayName = display_name.as_mut_ptr();
        bi.lpszTitle = title_w.as_ptr();
        bi.ulFlags = BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE;

        unsafe {
            let pidl = SHBrowseForFolderW(&bi);
            if pidl.is_null() {
                return None;
            }
            let mut path_buf = [0u16; 260];
            let ok = SHGetPathFromIDListW(pidl, path_buf.as_mut_ptr());
            CoTaskMemFree(pidl as *const _);
            if ok == 0 {
                return None;
            }
            let end = path_buf
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(path_buf.len());
            Some(PathBuf::from(String::from_utf16_lossy(&path_buf[..end])))
        }
    }
}
