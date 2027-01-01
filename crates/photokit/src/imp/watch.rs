//! Being told by Photos that something changed. What it was is asked with a change token (`changes.rs`).

use lightcraft_provider::{Wake, Watching};
use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AllocAnyThread, DefinedClass, define_class, extern_protocol, msg_send};
use objc2_photos::{PHPhotoLibrary, PHPhotoLibraryAvailabilityObserver};

extern_protocol!(
    /// `PHPhotoLibrary.h`, macOS 27. Not in `objc2-photos` yet.
    ///
    /// # Safety
    ///
    /// The method must have the signature of the header.
    unsafe trait PHPhotoLibraryPersistentChangesObserver: NSObjectProtocol {
        #[unsafe(method(photoLibraryPersistentChangesDidUpdate:))]
        #[unsafe(method_family = none)]
        unsafe fn changed(&self, library: Option<&PHPhotoLibrary>);
    }
);

define_class!(
    // SAFETY: NSObject has no rules for its subclasses, and this one implements no `Drop`.
    #[unsafe(super(NSObject))]
    #[ivars = Wake]
    struct Observer;

    // SAFETY: the protocol has no rules besides its methods.
    unsafe impl NSObjectProtocol for Observer {}

    // SAFETY: the signature is that of the header. PhotoKit calls it on a queue of its own: what it uses can be used
    // from any thread, and it reads nothing of the library.
    unsafe impl PHPhotoLibraryPersistentChangesObserver for Observer {
        #[unsafe(method(photoLibraryPersistentChangesDidUpdate:))]
        fn changed(&self, _library: Option<&PHPhotoLibrary>) {
            (self.ivars())();
        }
    }

    // SAFETY: as above. The check before the next look says what has become of the library.
    unsafe impl PHPhotoLibraryAvailabilityObserver for Observer {
        #[unsafe(method(photoLibraryDidBecomeUnavailable:))]
        fn unavailable(&self, _library: &PHPhotoLibrary) {
            (self.ivars())();
        }
    }
);

impl Observer {
    fn new(wake: Wake) -> Retained<Self> {
        let this = Self::alloc().set_ivars(wake);
        // SAFETY: `init` of NSObject, which takes nothing and always succeeds.
        unsafe { msg_send![super(this), init] }
    }
}

/// Photos holds the observer weakly, so it is kept here.
struct Registered {
    library: Retained<PHPhotoLibrary>,
    observer: Retained<Observer>,
}

pub(super) fn watch(wake: Wake) -> Watching {
    let observer = Observer::new(wake);
    // SAFETY: both take an object of the protocol, and no more. The first is there from macOS 27, the oldest that a
    // library is opened on.
    let library = unsafe {
        let library = PHPhotoLibrary::sharedPhotoLibrary();
        let changes: &ProtocolObject<dyn PHPhotoLibraryPersistentChangesObserver> = ProtocolObject::from_ref(&*observer);
        let _: () = msg_send![&library, registerPersistentChangesObserver: changes];
        library.registerAvailabilityObserver(ProtocolObject::from_ref(&*observer));
        library
    };
    Box::new(Registered { library, observer })
}

impl Drop for Registered {
    fn drop(&mut self) {
        // SAFETY: as when they were registered.
        unsafe {
            let changes: &ProtocolObject<dyn PHPhotoLibraryPersistentChangesObserver> = ProtocolObject::from_ref(&*self.observer);
            let _: () = msg_send![&self.library, unregisterPersistentChangesObserver: changes];
            self.library.unregisterAvailabilityObserver(ProtocolObject::from_ref(&*self.observer));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use objc2::{ClassType, sel};

    use super::*;

    /// The names were written by hand. No library is reached: only classes are asked, and our own object.
    #[test]
    fn photos_knows_the_observer_and_its_call_wakes() {
        for name in [sel!(registerPersistentChangesObserver:), sel!(unregisterPersistentChangesObserver:)] {
            if objc2::available!(macos = 27) {
                assert!(PHPhotoLibrary::class().instance_method(name).is_some(), "{name}");
            }
        }
        let woken = Arc::new(AtomicUsize::new(0));
        let counted = woken.clone();
        let observer = Observer::new(Arc::new(move || {
            counted.fetch_add(1, Ordering::Relaxed);
        }));
        // SAFETY: the signature above, with no library.
        let _: () = unsafe { msg_send![&observer, photoLibraryPersistentChangesDidUpdate: None::<&PHPhotoLibrary>] };
        assert_eq!(woken.load(Ordering::Relaxed), 1);
    }
}
