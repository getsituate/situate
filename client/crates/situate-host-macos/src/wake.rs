pub fn observe_wake(on_wake: impl Fn() + Send + Sync + 'static) -> std::io::Result<impl Drop> {
    use objc2::{rc::Retained, runtime::ProtocolObject};
    use objc2_app_kit::{NSWorkspace, NSWorkspaceDidWakeNotification};
    use objc2_foundation::NSObjectProtocol;

    struct Observer(Retained<ProtocolObject<dyn NSObjectProtocol>>);
    impl Drop for Observer {
        fn drop(&mut self) {
            // The token belongs to the workspace center, not the default center.
            unsafe {
                NSWorkspace::sharedWorkspace()
                    .notificationCenter()
                    .removeObserver(self.0.as_ref())
            };
        }
    }

    let wake = block2::RcBlock::new(move |_| on_wake());
    // The center copies the block. The application owns the observer until run returns.
    Ok(Observer(unsafe {
        NSWorkspace::sharedWorkspace()
            .notificationCenter()
            .addObserverForName_object_queue_usingBlock(
                Some(NSWorkspaceDidWakeNotification),
                None,
                None,
                &wake,
            )
    }))
}
