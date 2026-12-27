//! The desktop window. It shows the receiver's own page, so both interfaces are the same one.
//! GTK and WebKit are loaded when it starts: building it for a Raspberry Pi needs none of their files.

use std::error::Error;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::net::TcpStream;
use std::process::Command;
use std::ptr::null_mut;
use std::thread::sleep;
use std::time::Duration;

type Widget = *mut c_void;

/// WebKit, and with it GTK. The second one is for systems from before 2022.
fn webkit() -> Result<*mut c_void, Box<dyn Error>> {
    for name in [c"libwebkit2gtk-4.1.so.0", c"libwebkit2gtk-4.0.so.37"] {
        // SAFETY: a system library, whose start-up code we trust.
        let library = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW) };
        if !library.is_null() {
            return Ok(library);
        }
    }
    Err("please install libwebkit2gtk-4.1-0".into())
}

/// SAFETY: `F` must be the function's real type.
unsafe fn function<F: Copy>(library: *mut c_void, name: &CStr) -> Result<F, Box<dyn Error>> {
    const { assert!(size_of::<F>() == size_of::<*mut c_void>()) };
    // SAFETY: also finds functions of the libraries this one needs, so GTK's too.
    let address = unsafe { libc::dlsym(library, name.as_ptr()) };
    if address.is_null() {
        return Err(format!("{} is missing", name.to_string_lossy()).into());
    }
    Ok(unsafe { std::mem::transmute_copy(&address) })
}

fn run() -> Result<(), Box<dyn Error>> {
    let port: u16 = std::env::var("WIFI_AUDIO_PORT").ok().map_or(Ok(46000), |port| port.parse())?;
    let running = || TcpStream::connect(("127.0.0.1", port)).is_ok();
    if !running() {
        let _ = Command::new("systemctl").args(["--user", "start", "wifi-audio-receiver"]).status();
        for _ in 0..50 {
            if running() {
                break;
            }
            sleep(Duration::from_millis(100));
        }
    }
    let page = std::ffi::CString::new(format!("http://127.0.0.1:{port}/"))?;

    let library = webkit()?;
    // SAFETY: types as in the GTK 3 and WebKitGTK documentation, everything called from this one thread.
    unsafe {
        let set_program: extern "C" fn(*const c_char) = function(library, c"g_set_prgname")?;
        let init: extern "C" fn(*mut c_int, *mut c_void) -> c_int = function(library, c"gtk_init_check")?;
        let window_new: extern "C" fn(c_int) -> Widget = function(library, c"gtk_window_new")?;
        let set_title: extern "C" fn(Widget, *const c_char) = function(library, c"gtk_window_set_title")?;
        let set_icon: extern "C" fn(Widget, *const c_char) = function(library, c"gtk_window_set_icon_name")?;
        let set_size: extern "C" fn(Widget, c_int, c_int) = function(library, c"gtk_window_set_default_size")?;
        let view_new: extern "C" fn() -> Widget = function(library, c"webkit_web_view_new")?;
        let load: extern "C" fn(Widget, *const c_char) = function(library, c"webkit_web_view_load_uri")?;
        let add: extern "C" fn(Widget, Widget) = function(library, c"gtk_container_add")?;
        let show: extern "C" fn(Widget) = function(library, c"gtk_widget_show_all")?;
        let connect: extern "C" fn(Widget, *const c_char, *mut c_void, *mut c_void, *mut c_void, c_int) -> libc::c_ulong =
            function(library, c"g_signal_connect_data")?;
        let quit: *mut c_void = function(library, c"gtk_main_quit")?;
        let main: extern "C" fn() = function(library, c"gtk_main")?;

        set_program(c"wifi-audio-receiver".as_ptr()); // ties the window to its entry in the app menu
        if init(null_mut(), null_mut()) == 0 {
            return Err(format!("no screen here. Open port {port} of this machine in a browser instead").into());
        }
        let (window, view) = (window_new(0), view_new());
        set_title(window, c"WiFi Audio Receiver".as_ptr());
        set_icon(window, c"wifi-audio-receiver".as_ptr());
        set_size(window, 440, 860);
        add(window, view);
        load(view, page.as_ptr());
        connect(window, c"destroy".as_ptr(), quit, null_mut(), null_mut(), 0);
        show(window);
        main();
    }
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("wifi-audio-receiver-window: {e}");
        std::process::exit(1);
    }
}
