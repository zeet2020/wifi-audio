//! Output devices on systems where PipeWire handles sound.

use crate::{CHANNELS, Event, RATE, State, Targets};
use pipewire as pw;
use pw::{core::CoreRc, properties::properties, spa, stream::StreamRc};
use spa::param::audio::{AudioFormat, AudioInfoRaw, MAX_CHANNELS};
use std::cell::RefCell;
use std::error::Error;
use std::sync::mpsc::Receiver;

/// One output device in the mixer. Dropping it removes the device.
pub struct Output {
    _listener: pw::stream::StreamListener<()>,
    stream: StreamRc,
}

impl Drop for Output {
    fn drop(&mut self) {
        // Stops the realtime thread before the listener it calls is freed.
        let _ = self.stream.disconnect();
    }
}

impl Output {
    fn new(core: &CoreRc, node_name: &str, label: &str, targets: Targets) -> Result<Self, Box<dyn Error>> {
        let stream = StreamRc::new(
            core.clone(),
            node_name, // WirePlumber remembers the volume by this
            properties! {
                *pw::keys::MEDIA_CLASS => "Audio/Sink",
                *pw::keys::NODE_NAME => node_name,
                *pw::keys::NODE_DESCRIPTION => label,
                *pw::keys::NODE_VIRTUAL => "true",
                *pw::keys::NODE_LATENCY => "256/48000",
            },
        )?;

        let _listener = stream
            .add_local_listener_with_user_data(())
            .state_changed(|_, _, _, state| {
                if let pw::stream::StreamState::Error(e) = state {
                    eprintln!("wifi-audio: {e}");
                    std::process::exit(1); // systemd restarts us
                }
            })
            .process(move |stream, _| {
                let Some(mut buffer) = stream.dequeue_buffer() else { return };
                let Some(data) = buffer.datas_mut().first_mut() else { return };
                let start = data.chunk().offset() as usize;
                let end = start + data.chunk().size() as usize;
                let Some(pcm) = data.data().and_then(|d| d.get(start..end)) else { return };
                crate::send_to_all(&targets, pcm);
            })
            .register()?;

        let mut info = AudioInfoRaw::new();
        info.set_format(AudioFormat::S16BE); // RTP L16 is big endian
        info.set_rate(RATE);
        info.set_channels(CHANNELS);
        let mut position = [0; MAX_CHANNELS];
        position[0] = spa::sys::SPA_AUDIO_CHANNEL_FL;
        position[1] = spa::sys::SPA_AUDIO_CHANNEL_FR;
        info.set_position(position);

        let format = spa::pod::serialize::PodSerializer::serialize(
            std::io::Cursor::new(Vec::new()),
            &spa::pod::Value::Object(spa::pod::Object {
                type_: spa::utils::SpaTypes::ObjectParamFormat.as_raw(),
                id: spa::param::ParamType::EnumFormat.as_raw(),
                properties: info.into(),
            }),
        )?
        .0
        .into_inner();

        stream.connect(
            spa::utils::Direction::Input,
            None,
            pw::stream::StreamFlags::MAP_BUFFERS | pw::stream::StreamFlags::RT_PROCESS,
            &mut [spa::pod::Pod::from_bytes(&format).ok_or("bad format pod")?],
        )?;
        Ok(Output { _listener, stream })
    }
}

pub fn run(state: State<Output>, events: Receiver<Event>) -> Result<(), Box<dyn Error>> {
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&mainloop, None)?;
    let core = context.connect_rc(None)?;
    let _core_listener = core
        .add_listener_local()
        .error(|id, _, res, message| {
            const EPIPE: i32 = 32;
            if id == pw::core::PW_ID_CORE && res == -EPIPE {
                eprintln!("wifi-audio: lost audio server ({message})");
                std::process::exit(1); // systemd restarts us
            }
        })
        .register();

    // Hands the events over to PipeWire's own loop, which this thread runs.
    let (sender, receiver) = pw::channel::channel();
    std::thread::spawn(move || events.iter().try_for_each(|event| sender.send(event)));
    let state = RefCell::new(state);
    let _attached = receiver.attach(mainloop.loop_(), {
        let mainloop = mainloop.clone();
        move |event| {
            let add = |node: &str, label: &str, targets| Output::new(&core, node, label, targets);
            if !state.borrow_mut().handle(event, add) {
                mainloop.quit();
            }
        }
    });
    mainloop.run();
    Ok(())
}
