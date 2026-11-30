use std::path::Path;

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows_sys::Win32::System::Threading::CreateMutexW;

use crate::session;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Primary,
    Secondary,
}

impl Role {
    fn from_already_exists(already_exists: bool) -> Self {
        if already_exists {
            Self::Secondary
        } else {
            Self::Primary
        }
    }

    pub fn launch(self) -> session::Launch {
        session::Launch {
            restore: self == Self::Primary,
        }
    }

    pub fn saves(self) -> bool {
        self == Self::Primary
    }
}

pub struct Claim {
    handle: HANDLE,
    role: Role,
}

impl Claim {
    pub fn role(&self) -> Role {
        self.role
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { CloseHandle(self.handle) };
        }
    }
}

/// Holds the claim for as long as it lives: the mutex exists only while a
/// handle to it is open, so dropping this hands the role to the next launch.
pub fn claim(data_dir: Option<&Path>) -> Claim {
    let name = crate::chrome::wide(&object_name(data_dir));
    // GetLastError only reports ERROR_ALREADY_EXISTS if nothing runs in between.
    let (handle, last) = unsafe {
        let handle = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        (handle, GetLastError())
    };
    let role = if handle.is_null() {
        Role::Primary
    } else {
        Role::from_already_exists(last == ERROR_ALREADY_EXISTS)
    };
    Claim { handle, role }
}

// A Win32 object name takes no backslash past its namespace prefix, so the
// directory is hashed rather than pasted in.
fn object_name(data_dir: Option<&Path>) -> String {
    let key = data_dir
        .map(|dir| dir.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    format!(r"Local\foothy-primary-{:016x}", fnv1a(key.as_bytes()))
}

// Not a std hasher: two processes must agree on the name, and SipHash's seed
// and output are not promised to stay the same between Rust releases.
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_instance_restores_and_saves_and_the_next_does_neither() {
        let primary = Role::from_already_exists(false);
        let secondary = Role::from_already_exists(true);
        assert_eq!(primary, Role::Primary);
        assert_eq!(secondary, Role::Secondary);
        assert!(primary.launch().restore, "the primary restores the session");
        assert!(primary.saves());
        assert!(
            !secondary.launch().restore,
            "a second window must not rebuild the saved workspace"
        );
        assert!(
            !secondary.saves(),
            "a second window must not overwrite the primary's session"
        );
    }

    #[test]
    fn the_name_follows_the_data_directory_and_is_a_legal_object_name() {
        let one = object_name(Some(Path::new(r"C:\Users\ana\AppData\Roaming\foothy")));
        let two = object_name(Some(Path::new(r"D:\branch-b\foothy")));
        let none = object_name(None);
        assert_ne!(one, two, "two data directories are two instances");
        assert_ne!(one, none);

        for name in [&one, &two, &none] {
            let tail = name.strip_prefix(r"Local\").expect("the local namespace");
            assert!(
                !tail.contains('\\') && !tail.contains('/') && !tail.contains(':'),
                "illegal in a Win32 object name: {name}"
            );
            assert!(tail.len() < 128, "{name}");
        }
        assert_eq!(
            one,
            object_name(Some(Path::new(r"c:\users\ana\appdata\roaming\FOOTHY"))),
            "Windows paths do not differ by case"
        );
    }

    #[test]
    fn only_the_first_claim_is_primary_and_dropping_it_hands_the_role_on() {
        let dir = std::env::temp_dir().join("foothy-claim-test");
        let first = claim(Some(&dir));
        let second = claim(Some(&dir));
        let other_dir = claim(Some(&dir.join("elsewhere")));
        assert_eq!(first.role(), Role::Primary);
        assert_eq!(
            second.role(),
            Role::Secondary,
            "a concurrent claim on the same data directory is not primary"
        );
        assert_eq!(
            other_dir.role(),
            Role::Primary,
            "another data directory is another instance"
        );

        drop(second);
        assert_eq!(
            claim(Some(&dir)).role(),
            Role::Secondary,
            "the first claim still holds it"
        );
        drop(first);
        assert_eq!(
            claim(Some(&dir)).role(),
            Role::Primary,
            "the role must come back when the holder goes"
        );
    }

    #[test]
    fn the_hash_spreads_and_stays_put() {
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a(b"foobar"), 0x85944171f73967e8);
        assert_ne!(fnv1a(b"ab"), fnv1a(b"ba"));
    }
}
