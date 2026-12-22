//! Closing is terminal. All exits (panel, menu, WM_CLOSE) share one owner.
use std::sync::atomic::{AtomicU8, Ordering::*};
#[derive(Default)]
pub struct Exit(AtomicU8);
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
#[repr(u8)]
pub enum Phase {
    Live,
    Disarm,
    Unregister,
    Drain,
    Disconnect,
    Destroy,
    Exit,
}
impl Exit {
    pub fn start(&self) -> bool {
        self.advance(Phase::Disarm)
    }
    pub fn closing(&self) -> bool {
        self.0.load(Acquire) != 0
    }
    fn advance(&self, next: Phase) -> bool {
        let n = next as u8;
        n > 0 && self.0.compare_exchange(n - 1, n, AcqRel, Acquire).is_ok()
    }
    /// Each bounded phase must complete before the next owner touches a resource.
    pub async fn finish(
        &self,
        unregister: impl Future<Output = ()>,
        drain: impl Future<Output = ()>,
        disconnect: impl Future<Output = ()>,
        destroy: impl Future<Output = ()>,
        exit: impl FnOnce(),
    ) {
        if !self.advance(Phase::Unregister) {
            return;
        }
        unregister.await;
        self.advance(Phase::Drain);
        drain.await;
        self.advance(Phase::Disconnect);
        disconnect.await;
        self.advance(Phase::Destroy);
        destroy.await;
        self.advance(Phase::Exit);
        exit();
    }
}
#[cfg(test)]
mod tests {
    use super::{Exit, Phase::*};
    #[test]
    fn one_owner_and_ordered_resources() {
        let q = Exit::default();
        assert!(!q.closing());
        assert!(!q.advance(Drain));
        for phase in [
            Disarm,
            Unregister,
            Drain,
            Disconnect,
            Destroy,
            super::Phase::Exit,
        ] {
            assert!(q.advance(phase));
            assert!(q.closing());
            assert!(!q.advance(phase));
            assert!(!q.advance(Disarm));
        }
    }

    #[test]
    fn competing_quit_paths_release_once_in_order() {
        use std::{
            cell::RefCell,
            task::{Context, Waker},
        };
        let q = Exit::default();
        let log = RefCell::new(Vec::new());
        let cleanup = || {
            q.finish(
                async {
                    log.borrow_mut().push("hotkey, hooks, raw");
                },
                async {
                    log.borrow_mut().push("capture, audio, websocket");
                },
                async {
                    log.borrow_mut().push("ssh");
                },
                async {
                    log.borrow_mut().push("bar, views");
                },
                || log.borrow_mut().push("exit"),
            )
        };
        let mut cx = Context::from_waker(Waker::noop());
        assert!(q.start());
        for _ in 0..3 {
            assert!(std::pin::pin!(cleanup()).poll(&mut cx).is_ready());
        }
        assert_eq!(
            log.take(),
            [
                "hotkey, hooks, raw",
                "capture, audio, websocket",
                "ssh",
                "bar, views",
                "exit"
            ]
        );
    }
}
