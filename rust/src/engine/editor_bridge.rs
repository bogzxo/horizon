//! Native editor client. Only explicit startup or a nonempty HORIZON_EDITOR_BRIDGE
//! connects. Disconnection leaves the game running until the host requests reconnect.
use super::*;
use crate::capture::{Capture, Sink, log};
use bridge::{Bridge2DSession, BridgeClient, BridgeHostError, FrameTransport, HelloMessage};
use std::sync::mpsc::{self, Receiver, TryRecvError};

pub struct EditorBridge {
    client: BridgeClient,
    session: Bridge2DSession,
    handler: LocalBridge,
    pending: Option<Receiver<Option<Capture>>>,
    connected: bool,
}
impl EditorBridge {
    pub fn is_connected(&self) -> bool {
        self.connected && self.client.is_connected()
    }
    pub fn with_reload(
        mut self,
        handler: impl FnMut(&mut GameEngine, &str) -> Result<usize, String> + 'static,
    ) -> Self {
        self.handler = self.handler.with_reload(handler);
        self
    }
    fn disconnect(&mut self, error: impl std::fmt::Display) {
        self.connected = false;
        self.pending = None;
        self.handler.link.set_waker(None);
        self.client.disconnect();
        #[cfg(feature = "audio")]
        self.handler.restore_volume();
        log(&format!("[Bridge] {error}"));
    }
    fn dispatch(&mut self, engine: &mut GameEngine) -> Result<(), BridgeHostError> {
        // Use the session's protocol decoding, handshake, bounds and size processing,
        // then dispatch on the simulation thread where the live engine is available.
        let mut accepted = self.session.is_handshake_accepted();
        let messages = self.session.poll()?;
        self.session.drain_input();
        for msg in messages {
            if let Msg::HelloAck(ack) = msg {
                if !ack.accepted || ack.protocol_version != bridge::PROTOCOL_VERSION {
                    return Err(BridgeHostError::Disconnected);
                }
                accepted = true;
                let (w, h, _) = self.session.size();
                engine
                    .scenes
                    .commands
                    .request_inner_size(WindowSize::Physical([w, h]));
                self.session.send_state(self.handler.state(engine))?;
            } else if accepted && let Some(reply) = self.handler.respond(engine, msg) {
                self.session.send(&reply)?;
            }
        }
        Ok(())
    }
}
impl GameEngine {
    fn editor_hello(&self) -> HelloMessage {
        let size = (self.viewport.size() * self.scale_factor)
            .max(Vec2::ONE)
            .as_ivec2();
        HelloMessage {
            protocol_version: bridge::PROTOCOL_VERSION,
            pid: std::process::id() as i32,
            process_name: std::env::current_exe()
                .ok()
                .and_then(|p| p.file_stem().map(|v| v.to_string_lossy().into_owned()))
                .unwrap_or_else(|| "Horizon".into()),
            scene_name: self
                .scenes
                .layers
                .last()
                .map_or("", |l| l.scene.name())
                .into(),
            width: size.x,
            height: size.y,
            external_memory_kind: None,
            hdr: Some(false),
            debugger: None,
            word: None,
        }
    }
    pub(crate) fn connect_environment_bridge(&mut self) {
        if self.resources.contains::<EditorBridge>() {
            return;
        }
        if let Some(client) = BridgeClient::from_environment()
            && let Err(err) = client
                .map_err(|e| e.to_string())
                .and_then(|c| self.connect_editor_bridge(c))
        {
            log(&format!("[Bridge] {err}"));
        }
    }
    pub fn connect_editor_bridge(&mut self, mut client: BridgeClient) -> Result<(), String> {
        let hello = self.editor_hello();
        let link = client.connect().map_err(|e| e.to_string())?;
        link.set_waker(self.waker.clone());
        let mut session =
            Bridge2DSession::new(link.clone(), hello.width as u32, hello.height as u32)
                .map_err(|e| e.to_string())?;
        session
            .set_frame_transport(FrameTransport::SharedMemory)
            .map_err(|e| e.to_string())?;
        session.send_hello(&hello).map_err(|e| e.to_string())?;
        self.resources.insert(EditorBridge {
            client,
            session,
            handler: LocalBridge::new(link),
            pending: None,
            connected: true,
        });
        Ok(())
    }
    pub fn reconnect_editor_bridge(&mut self) -> Result<(), String> {
        let hello = self.editor_hello();
        let editor = self
            .resources
            .get_mut::<EditorBridge>()
            .ok_or("no editor connected")?;
        if editor.is_connected() {
            return Ok(());
        }
        editor.connected = false;
        editor.pending = None;
        let link = editor.client.connect().map_err(|e| e.to_string())?;
        link.set_waker(self.waker.clone());
        editor
            .session
            .reconnect(link.clone(), &hello)
            .map_err(|e| e.to_string())?;
        editor.handler.link = link;
        editor.connected = true;
        Ok(())
    }
    pub(crate) fn dispatch_editor_bridge(&mut self) {
        let Some(mut editor) = self.resources.remove::<EditorBridge>() else {
            return;
        };
        if editor.connected
            && let Err(e) = editor.dispatch(self)
        {
            editor.disconnect(e);
        }
        if !self.resources.contains::<EditorBridge>() {
            self.resources.insert(editor);
        }
    }
    pub(crate) fn editor_frame_sink(&mut self) -> Option<Sink> {
        let editor = self.resources.get_mut::<EditorBridge>()?;
        if !editor.connected || !editor.session.is_handshake_accepted() || editor.pending.is_some()
        {
            return None;
        }
        let (tx, rx) = mpsc::sync_channel(1);
        editor.pending = Some(rx);
        Some(Sink::Pixels(Box::new(move |frame| {
            let _ = tx.try_send(frame.ok());
        })))
    }
    pub(crate) fn editor_frame_pending(&self) -> bool {
        self.resources
            .get::<EditorBridge>()
            .is_some_and(|e| e.pending.is_some())
    }
    /// True only while the GPU copy is outstanding. No redraw is scheduled for publication.
    pub(crate) fn publish_editor_frame(&mut self) -> bool {
        let Some(editor) = self.resources.get_mut::<EditorBridge>() else {
            return false;
        };
        let Some(rx) = editor.pending.take() else {
            return false;
        };
        let frame = match rx.try_recv() {
            Ok(Some(frame)) => frame,
            Err(TryRecvError::Empty) => {
                editor.pending = Some(rx);
                return true;
            }
            _ => return false,
        };
        let interval = self
            .diagnostics
            .snapshot()
            .last_frame
            .map_or(0., |f| f.since_last_ms);
        let fps = if interval > 0. { 1000. / interval } else { 0. };
        let ticks = (self.runtime * 1e9) as i64;
        if let Err(e) = editor.session.publish_cpu_frame(
            frame.width,
            frame.height,
            &frame.rgba,
            ticks,
            interval,
            fps,
        ) && !matches!(e, BridgeHostError::QueueFull(_))
        {
            editor.disconnect(e);
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_accepted_sessions_receive_frames_and_control_the_engine() {
        let mut engine = GameEngine::new(Default::default());
        engine.resize([64, 32], 1.);
        let (link, mut tool) = MemoryLink::pair();
        let mut session = Bridge2DSession::new(link.clone(), 64, 32).unwrap();
        session.send_hello(&engine.editor_hello()).unwrap();
        assert!(matches!(
            tool.try_read_message().unwrap(),
            Some(Msg::Hello(_))
        ));
        engine.resources.insert(EditorBridge {
            client: BridgeClient::new("test").unwrap(),
            session,
            handler: LocalBridge::new(link),
            pending: None,
            connected: true,
        });
        assert!(engine.editor_frame_sink().is_none());
        tool.send(&Msg::Control {
            action: Control::Pause,
            value: None,
        })
        .unwrap();
        tool.send(&Msg::HelloAck(bridge::HelloAck {
            protocol_version: bridge::PROTOCOL_VERSION,
            accepted: true,
            width: None,
            height: None,
            scale: None,
            transport: None,
            hdr: None,
        }))
        .unwrap();
        engine.dispatch_editor_bridge();
        assert!(!engine.scenes.paused);
        assert!(matches!(
            tool.try_read_message().unwrap(),
            Some(Msg::State(_))
        ));
        tool.send(&Msg::Control {
            action: Control::Pause,
            value: None,
        })
        .unwrap();
        engine.dispatch_editor_bridge();
        assert!(engine.scenes.paused);
        let Some(Sink::Pixels(done)) = engine.editor_frame_sink() else {
            panic!("frame expected")
        };
        assert!(engine.editor_frame_sink().is_none());
        done(Ok(Capture {
            width: 1,
            height: 1,
            rgba: vec![1, 2, 3, 255],
        }));
        assert!(!engine.publish_editor_frame());
        assert!(matches!(
            tool.try_read_message().unwrap(),
            Some(Msg::State(_))
        ));
        assert!(matches!(
            tool.try_read_message().unwrap(),
            Some(Msg::FrameReady(_))
        ));
        tool.close();
        engine.dispatch_editor_bridge();
        assert!(engine.editor_frame_sink().is_none());
    }
}
