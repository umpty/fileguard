//! Shows one notification under the name and the mark of fileguard. This runs in a process of its
//! own, inside the application that [`crate::app`] makes, because macOS takes both from there.
#![expect(
    unsafe_code,
    reason = "UserNotifications is an Objective-C framework, loaded only when it is needed"
)]

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::io;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::{Duration, Instant};

use crate::app::IDENTIFIER;

type Object = *mut c_void;

const OBJECTIVE_C: &CStr = c"/usr/lib/libobjc.A.dylib";
const FOUNDATION: &CStr = c"/System/Library/Frameworks/Foundation.framework/Foundation";
const NOTIFICATIONS: &CStr =
    c"/System/Library/Frameworks/UserNotifications.framework/UserNotifications";
const ALERTS: u64 = 4;
const WAITING: i32 = -1;
const DENIED: i32 = 1;
const GLOBAL_WITH_SIGNATURE: c_int = 1 << 28 | 1 << 30;

static ALLOWED: AtomicI32 = AtomicI32::new(WAITING);
static STATUS: AtomicI32 = AtomicI32::new(WAITING);
static ADDED: AtomicI32 = AtomicI32::new(WAITING);

/// What became of a notification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shown {
    Yes,
    /// The user turned the notifications of fileguard off.
    Forbidden,
    /// The user has not answered the question of macOS yet.
    Undecided,
    Failed,
}

#[repr(C)]
struct Description {
    reserved: usize,
    size: usize,
    signature: *const c_char,
}

#[repr(C)]
struct Block {
    class: *const c_void,
    flags: c_int,
    reserved: c_int,
    call: *const c_void,
    description: *const Description,
}

extern "C" fn allowed(_: *const Block, granted: bool, _: Object) {
    ALLOWED.store(i32::from(granted), Ordering::SeqCst);
}

/// Gets the settings that the user made for the notifications of fileguard.
extern "C" fn told(_: *const Block, settings: Object) {
    if let Ok(runtime) = Runtime::load() {
        // SAFETY: authorizationStatus takes nothing and returns a whole number.
        let status = unsafe { runtime.send(settings, c"authorizationStatus", []) };
        STATUS.store(i32::try_from(status.addr()).unwrap_or(0), Ordering::SeqCst);
    }
}

extern "C" fn added(_: *const Block, error: Object) {
    ADDED.store(i32::from(error.is_null()), Ordering::SeqCst);
}

struct Runtime {
    class: unsafe extern "C" fn(*const c_char) -> Object,
    selector: unsafe extern "C" fn(*const c_char) -> *const c_void,
    send: *mut c_void,
    global_block: *const c_void,
}

impl Runtime {
    fn load() -> io::Result<Self> {
        let library = |path: &CStr| {
            // SAFETY: these are libraries of the system, whose start code may run at any time.
            let handle = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_LAZY) };
            if handle.is_null() {
                Err(io::Error::other(format!("cannot load {path:?}")))
            } else {
                Ok(handle)
            }
        };
        let find = |library: *mut c_void, name: &CStr| {
            // SAFETY: the library is open and stays open.
            let address = unsafe { libc::dlsym(library, name.as_ptr()) };
            if address.is_null() {
                Err(io::Error::other(format!("cannot find {name:?}")))
            } else {
                Ok(address)
            }
        };
        let runtime = library(OBJECTIVE_C)?;
        library(FOUNDATION)?;
        library(NOTIFICATIONS)?;
        // SAFETY: both functions have exactly these signatures in the Objective-C runtime.
        unsafe {
            Ok(Self {
                class: std::mem::transmute::<
                    *mut c_void,
                    unsafe extern "C" fn(*const c_char) -> Object,
                >(find(runtime, c"objc_getClass")?),
                selector: std::mem::transmute::<
                    *mut c_void,
                    unsafe extern "C" fn(*const c_char) -> *const c_void,
                >(find(runtime, c"sel_registerName")?),
                send: find(runtime, c"objc_msgSend")?,
                global_block: find(libc::RTLD_DEFAULT, c"_NSConcreteGlobalBlock")?,
            })
        }
    }

    fn class(&self, name: &CStr) -> io::Result<Object> {
        // SAFETY: the name is a C string.
        let class = unsafe { (self.class)(name.as_ptr()) };
        if class.is_null() {
            Err(io::Error::other(format!("cannot find {name:?}")))
        } else {
            Ok(class)
        }
    }

    /// Sends a message with up to three arguments that are pointers or whole numbers.
    ///
    /// # Safety
    /// The object has to have a method of this name that takes these arguments and returns an
    /// object or nothing.
    unsafe fn send<const COUNT: usize>(
        &self,
        object: Object,
        name: &CStr,
        arguments: [*const c_void; COUNT],
    ) -> Object {
        type Method = unsafe extern "C" fn(
            Object,
            *const c_void,
            *const c_void,
            *const c_void,
            *const c_void,
        ) -> Object;
        let argument = |index| arguments.get(index).copied().unwrap_or(std::ptr::null());
        // SAFETY: pointers and whole numbers are passed the same way, and a method does not look at
        // arguments that it does not have. The caller vouches for the rest.
        unsafe {
            let selector = (self.selector)(name.as_ptr());
            let send = std::mem::transmute::<*mut c_void, Method>(self.send);
            send(object, selector, argument(0), argument(1), argument(2))
        }
    }

    fn string(&self, text: &str) -> io::Result<Object> {
        let text = CString::new(text.replace('\0', " "))?;
        let class = self.class(c"NSString")?;
        // SAFETY: stringWithUTF8String: takes a C string and returns a string or null.
        let string = unsafe { self.send(class, c"stringWithUTF8String:", [text.as_ptr().cast()]) };
        if string.is_null() {
            Err(io::Error::other("cannot make a string"))
        } else {
            Ok(string)
        }
    }

    /// Whether this process belongs to the application. Asking the framework from anywhere else
    /// ends the process.
    fn is_application(&self) -> io::Result<bool> {
        let class = self.class(c"NSBundle")?;
        // SAFETY: mainBundle and bundleIdentifier take nothing and return an object or null, and
        // UTF8String returns a C string that lives as long as the string.
        unsafe {
            let bundle = self.send(class, c"mainBundle", []);
            let name = self.send(bundle, c"bundleIdentifier", []);
            let name = self.send(name, c"UTF8String", []);
            Ok(!name.is_null() && CStr::from_ptr(name.cast()).to_bytes() == IDENTIFIER.as_bytes())
        }
    }
}

/// Shows a notification, after asking the user for permission the first time.
pub fn show(title: &str, text: &str, patience: Duration) -> io::Result<Shown> {
    let runtime = Runtime::load()?;
    if !runtime.is_application()? {
        return Err(io::Error::other(
            "this only works inside the application that fileguard on makes",
        ));
    }
    let on_allowed = Description {
        reserved: 0,
        size: size_of::<Block>(),
        signature: c"v20@?0B8@\"NSError\"12".as_ptr(),
    };
    let on_added = Description {
        signature: c"v16@?0@\"NSError\"8".as_ptr(),
        ..on_allowed
    };
    let block = |call: *const c_void, description: &Description| Block {
        class: runtime.global_block,
        flags: GLOBAL_WITH_SIGNATURE,
        reserved: 0,
        call,
        description,
    };
    let on_told = Description {
        signature: c"v16@?0@\"UNNotificationSettings\"8".as_ptr(),
        ..on_allowed
    };
    let told = Box::leak(Box::new(block(
        told as *const c_void,
        Box::leak(Box::new(on_told)),
    )));
    let (allowed, added) = (
        Box::leak(Box::new(block(
            allowed as *const c_void,
            Box::leak(Box::new(on_allowed)),
        ))),
        Box::leak(Box::new(block(
            added as *const c_void,
            Box::leak(Box::new(on_added)),
        ))),
    );
    let center = runtime.class(c"UNUserNotificationCenter")?;
    let content = runtime.class(c"UNMutableNotificationContent")?;
    let request = runtime.class(c"UNNotificationRequest")?;
    let (title, text, name) = (
        runtime.string(title)?,
        runtime.string(text)?,
        runtime.string("fileguard")?,
    );
    // SAFETY: these are methods of UserNotifications with these arguments. The blocks are never
    // freed, so they can be called at any time.
    unsafe {
        let center = runtime.send(center, c"currentNotificationCenter", []);
        runtime.send(
            center,
            c"requestAuthorizationWithOptions:completionHandler:",
            [
                std::ptr::without_provenance(usize::try_from(ALERTS).unwrap_or(0)),
                std::ptr::from_ref(allowed).cast(),
            ],
        );
        match wait(&ALLOWED, patience) {
            WAITING => return Ok(Shown::Undecided),
            0 => {
                runtime.send(
                    center,
                    c"getNotificationSettingsWithCompletionHandler:",
                    [std::ptr::from_ref(told).cast()],
                );
                return Ok(match wait(&STATUS, patience) {
                    DENIED => Shown::Forbidden,
                    _ => Shown::Failed,
                });
            }
            _ => {}
        }
        let content = runtime.send(content, c"new", []);
        runtime.send(content, c"setTitle:", [title.cast_const()]);
        runtime.send(content, c"setBody:", [text.cast_const()]);
        let request = runtime.send(
            request,
            c"requestWithIdentifier:content:trigger:",
            [name.cast_const(), content.cast_const(), std::ptr::null()],
        );
        runtime.send(
            center,
            c"addNotificationRequest:withCompletionHandler:",
            [request.cast_const(), std::ptr::from_ref(added).cast()],
        );
    }
    Ok(match wait(&ADDED, patience) {
        1 => Shown::Yes,
        _ => Shown::Failed,
    })
}

fn wait(answer: &AtomicI32, patience: Duration) -> i32 {
    let start = Instant::now();
    while answer.load(Ordering::SeqCst) == WAITING && start.elapsed() < patience {
        std::thread::sleep(Duration::from_millis(20));
    }
    answer.load(Ordering::SeqCst)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outside_the_application_nothing_is_asked() {
        let error = show("title", "text", Duration::ZERO).unwrap_err();
        assert!(error.to_string().contains("only works inside"));
        assert_eq!(ALLOWED.load(Ordering::SeqCst), WAITING);
    }
}
