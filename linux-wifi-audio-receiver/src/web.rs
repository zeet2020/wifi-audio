//! The interface: one page, what it shows, and what it can change.
//! No password, like the sound itself: for trusted networks only.

use crate::App;
use crate::speaker;
use std::io::Read;
use std::sync::atomic::Ordering::Relaxed;
use tiny_http::{Header, Method, Request, Response, Server};

pub fn serve(app: &App, server: &Server) {
    while let Ok(mut request) = server.recv() {
        let (status, kind, body) = answer(app, &mut request);
        let header = |line: &str| line.parse::<Header>().expect("valid header");
        let _ = request.respond(
            Response::from_string(body)
                .with_status_code(status)
                .with_header(header(&format!("Content-Type: {kind}; charset=utf-8")))
                .with_header(header("Cache-Control: no-store"))
                .with_header(header("Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data:; connect-src 'self'; frame-ancestors 'none'")),
        );
    }
}

fn answer(app: &App, request: &mut Request) -> (u16, &'static str, String) {
    match (request.method(), request.url()) {
        (Method::Get, "/") => (200, "text/html", include_str!("page.html").into()),
        (Method::Get, "/state") => (200, "application/json", state(app)),
        (Method::Get, "/speakers") => {
            let all: Vec<_> = speaker::list().iter().map(|(id, label)| format!("[{},{}]", json(id), json(label))).collect();
            (200, "application/json", format!("[{}]", all.join(",")))
        }
        (Method::Post, "/set") => {
            // Browsers do not let other web sites send this header, so those cannot change anything here.
            if !request.headers().iter().any(|h| h.field.equiv("X-WiFi-Audio")) {
                return (403, "text/plain", "missing X-WiFi-Audio header".into());
            }
            let mut body = String::new();
            let read = request.as_reader().take(1000).read_to_string(&mut body);
            match read.ok().and_then(|_| body.split_once('=')).and_then(|(key, value)| app.change(key, value)) {
                Some(()) => (200, "text/plain", String::new()),
                None => (400, "text/plain", "no such setting or value".into()),
            }
        }
        _ => (404, "text/plain", "not found".into()),
    }
}

fn state(app: &App) -> String {
    let s = app.settings.lock().unwrap().clone();
    let j = &app.jitter;
    let address = app.address().map_or(String::new(), |ip| format!("{ip}:{}", app.port));
    format!(
        "{{\"version\":{},\"name\":{},\"address\":{},\"running\":{},\"playing\":{},\"muted\":{},\"speakerWorks\":{},\
         \"speaker\":{},\"volume\":{},\"channel\":{},\"eq\":{:?},\"custom\":{:?},\"buffer\":{},\
         \"packets\":{},\"lost\":{},\"late\":{},\"underruns\":{},\"buffered\":{}}}",
        json(env!("CARGO_PKG_VERSION")), json(&s.name), json(&address), app.running.load(Relaxed),
        app.running.load(Relaxed) && j.playing.load(Relaxed), app.muted.load(Relaxed), app.speaker_works.load(Relaxed),
        json(&s.speaker), s.volume, s.channel, s.eq, s.custom, s.buffer_ms,
        j.packets.load(Relaxed), j.lost.load(Relaxed), j.late.load(Relaxed), j.underruns.load(Relaxed), j.buffered_ms(),
    )
}

/// `text` as a JSON string. Settings::set() lets no control characters in, but a sound card's name might have some.
fn json(text: &str) -> String {
    let clean: String = text.chars().filter(|c| !c.is_control()).collect();
    format!("\"{}\"", clean.replace('\\', "\\\\").replace('"', "\\\""))
}
