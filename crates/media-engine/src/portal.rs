#[cfg(target_os = "linux")]
mod linux_portal {
    use anyhow::{anyhow, Context, Result};
    use ashpd::desktop::screencast::{CursorMode, Screencast, SourceType};
    use ashpd::desktop::{PersistMode, Session};
    use std::os::fd::{AsRawFd, OwnedFd};
    use tracing::info;

    pub struct PortalScreenCastSession {
        pub node_id: u32,
        pub width: Option<u32>,
        pub height: Option<u32>,
        pub pipewire_fd: OwnedFd,
        /// Must stay alive for the entire duration of the PipeWire stream.
        _session: Session<'static, Screencast<'static>>,
    }

    impl PortalScreenCastSession {
        pub async fn acquire(prefer_virtual: bool) -> Result<Self> {
            let proxy = Screencast::new()
                .await
                .context("failed to connect to org.freedesktop.portal.ScreenCast over D-Bus")?;
            let session = proxy
                .create_session()
                .await
                .context("ScreenCast CreateSession failed")?;

            let mut sources = SourceType::Monitor | SourceType::Window;
            if prefer_virtual {
                sources |= SourceType::Virtual;
            }

            proxy
                .select_sources(
                    &session,
                    CursorMode::Embedded,
                    sources,
                    false,
                    None,
                    PersistMode::DoNot,
                )
                .await
                .context("ScreenCast SelectSources failed")?;

            let response = proxy
                .start(&session, None)
                .await
                .context("ScreenCast Start request failed")?
                .response()
                .context("ScreenCast portal request was cancelled or rejected")?;

            let stream = response
                .streams()
                .first()
                .ok_or_else(|| anyhow!("ScreenCast portal returned zero streams"))?;

            let node_id = stream.pipe_wire_node_id();
            let (width, height) = stream
                .size()
                .map(|(w, h)| (Some(w as u32), Some(h as u32)))
                .unwrap_or((None, None));

            let pipewire_fd = proxy
                .open_pipe_wire_remote(&session)
                .await
                .context("ScreenCast OpenPipeWireRemote failed")?;

            // Clear FD_CLOEXEC so the child GStreamer pipewiresrc process inherits the PipeWire FD.
            let raw_fd = pipewire_fd.as_raw_fd();
            unsafe {
                let flags = libc::fcntl(raw_fd, libc::F_GETFD);
                if flags >= 0 {
                    libc::fcntl(raw_fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC);
                }
            }

            info!(
                "XDG ScreenCast Portal active: PipeWire node_id={node_id}, fd={raw_fd}, size={width:?}x{height:?}"
            );

            Ok(Self {
                node_id,
                width,
                height,
                pipewire_fd,
                _session: session,
            })
        }

        pub fn raw_fd(&self) -> i32 {
            self.pipewire_fd.as_raw_fd()
        }
    }
}

#[cfg(target_os = "linux")]
pub use linux_portal::PortalScreenCastSession;

#[cfg(not(target_os = "linux"))]
pub struct PortalScreenCastSession;
