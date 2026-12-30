//! The per-app Settings URI was added in the April 2023 Windows 11 updates.
//! A successful launch doesn't prove that the page supports automation.
use super::{APP, HKCU, ensure_candidate};
use std::sync::OnceLock;
use winreg::HKLM;

#[derive(Clone, Debug)]
pub struct Environment {
    pub build: Option<u32>,
    pub revision: Option<u32>,
    pub language: String,
    pub packaged: bool,
    client: bool,
}

impl Environment {
    pub fn current() -> &'static Self {
        static ENV: OnceLock<Environment> = OnceLock::new();
        ENV.get_or_init(|| {
            let key = HKLM
                .open_subkey(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion")
                .ok();
            let string = |name: &str| key.as_ref()?.get_value::<String, _>(name).ok();
            Self {
                build: string("CurrentBuildNumber").and_then(|s| s.parse().ok()),
                revision: key.as_ref().and_then(|k| k.get_value("UBR").ok()),
                language: qingbox_shell::defaults::ui_language(),
                packaged: qingbox_shell::is_packaged(),
                client: string("InstallationType").as_deref() == Some("Client"),
            }
        })
    }

    fn supports_app_page(&self) -> bool {
        self.client
            && match self.build {
                Some(22000) => self.revision >= Some(1817),
                Some(22621) => self.revision >= Some(1555),
                Some(22631..) => true,
                _ => false,
            }
    }

    pub fn can_guide(&self) -> bool {
        !self.packaged && self.supports_app_page()
    }

    fn app_uri(&self) -> Option<String> {
        if !self.supports_app_page() {
            return None;
        }
        if self.packaged {
            let id = qingbox_shell::application_id()?.replace('!', "%21");
            Some(format!("ms-settings:defaultapps?registeredAUMID={id}"))
        } else {
            Some(format!("ms-settings:defaultapps?registeredAppUser={APP}"))
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Destination {
    Application,
    General,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LaunchError {
    Registration,
    Settings,
}

fn launch(
    uri: Option<&str>,
    open: impl Fn(Option<&str>) -> bool,
) -> Result<Destination, LaunchError> {
    if uri.is_some() && open(uri) {
        Ok(Destination::Application)
    } else if open(None) {
        Ok(Destination::General)
    } else {
        Err(LaunchError::Settings)
    }
}

/// Only register the candidate. The system picker owns the actual choice.
pub fn open() -> Result<Destination, LaunchError> {
    let env = Environment::current();
    if !env.packaged {
        let software = HKCU
            .open_subkey("Software")
            .map_err(|_| LaunchError::Registration)?;
        let exe = std::env::current_exe().map_err(|_| LaunchError::Registration)?;
        if ensure_candidate(&software, &exe).map_err(|_| LaunchError::Registration)? {
            qingbox_windows::refresh_shell();
        }
    }
    launch(env.app_uri().as_deref(), qingbox_windows::default_apps)
}

/// An explicit request for Settings should still work if registering an
/// additional handler is forbidden on a managed PC.
pub fn open_manual() -> Result<Destination, LaunchError> {
    match open() {
        Err(LaunchError::Registration) => launch(None, qingbox_windows::default_apps),
        result => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_by_build_and_installation_type() {
        for (build, revision, supported) in [
            (None, None, false),
            (Some(19045), Some(8000), false),
            (Some(22000), Some(1816), false),
            (Some(22000), Some(1817), true),
            (Some(22621), None, false),
            (Some(22621), Some(1554), false),
            (Some(22621), Some(1555), true),
            (Some(22631), None, true),
            (Some(26100), Some(10251), true),
            (Some(26200), None, true),
        ] {
            let mut env = Environment {
                build,
                revision,
                language: "ja-JP".into(),
                client: true,
                packaged: false,
            };
            assert_eq!(env.can_guide(), supported);
            assert_eq!(env.app_uri().is_some(), supported);
            env.packaged = true;
            assert!(!env.can_guide());
            env.packaged = false;
            env.client = false;
            assert!(!env.can_guide());
            assert!(env.app_uri().is_none());
        }
    }

    #[test]
    fn failed_deep_link_falls_back_to_general_settings_exactly_once() {
        let calls = std::cell::RefCell::new(vec![]);
        let result = launch(Some("page"), |url| {
            calls.borrow_mut().push(url.is_some());
            url.is_none()
        });
        assert_eq!(result, Ok(Destination::General));
        assert_eq!(calls.into_inner(), [true, false]);
        assert_eq!(launch(None, |_| false), Err(LaunchError::Settings));
        assert_eq!(launch(Some("page"), |_| true), Ok(Destination::Application));
    }
}
