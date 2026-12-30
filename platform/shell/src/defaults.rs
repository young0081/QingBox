//! Read effective handlers and operate the visible Windows Settings UI for the
//! file types the user explicitly submitted in the batch dialog.
mod picker;
mod timing;
use timing::Timing;

use std::{
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HWND},
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize,
            },
            SystemInformation::GetSystemWindowsDirectoryW,
            Threading::{
                OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
                QueryFullProcessImageNameW,
            },
            Variant::VARIANT,
        },
        UI::{
            Accessibility::*,
            Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE},
            Shell::{ASSOCF_NONE, ASSOCSTR, ASSOCSTR_APPID, ASSOCSTR_PROGID, AssocQueryStringW},
            WindowsAndMessaging::{GetClassNameW, GetForegroundWindow, IsWindowVisible},
        },
    },
    core::{HSTRING, PCWSTR, PWSTR},
};

pub const PROGID: &str = "QingBox.Archive";
pub const APP_NAME: &str = "轻匣 QingBox";

pub fn ui_language() -> String {
    use windows::Win32::Globalization::{GetUserDefaultUILanguage, LCIDToLocaleName};
    let mut name = [0; 85];
    // SAFETY: a LANGID with the default sort order is an LCID. The returned
    // count includes the terminator, or is zero for an unknown locale.
    let n = unsafe { LCIDToLocaleName(GetUserDefaultUILanguage().into(), Some(&mut name), 0) };
    if n <= 1 {
        return "unknown".into();
    }
    String::from_utf16_lossy(&name[..n as usize - 1])
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Interrupted {
    Stopped,
    Focus,
    Automation,
    Settings,
    MissingRow,
    Picker,
    Choice,
    Return,
    Unconfirmed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Confirmation {
    Batch,
    InSettings,
}

pub fn cancelled(stop: &AtomicBool) -> bool {
    // SAFETY: only observe Esc during a user-initiated batch. Latch cancellation
    // so releasing the key cannot restart a subsequent association.
    if unsafe { GetAsyncKeyState(i32::from(VK_ESCAPE.0)) } < 0 {
        stop.store(true, Ordering::Relaxed);
    }
    stop.load(Ordering::Relaxed)
}

fn association(ext: &str, property: ASSOCSTR) -> Option<String> {
    let name = HSTRING::from(format!(".{ext}"));
    let mut buf = [0_u16; 512];
    let mut len = buf.len() as u32;
    // SAFETY: name is terminated and len describes the writable buffer in UTF-16 units.
    let hr = unsafe {
        AssocQueryStringW(
            ASSOCF_NONE,
            property,
            &name,
            PCWSTR::null(),
            Some(PWSTR(buf.as_mut_ptr())),
            &mut len,
        )
    };
    if hr != windows::Win32::Foundation::S_OK {
        return None;
    }
    String::from_utf16(buf.get(..len.checked_sub(1)? as usize)?).ok()
}

pub fn is_default(ext: &str) -> bool {
    if let Some(id) = super::application_id() {
        return association(ext, ASSOCSTR_APPID)
            .is_some_and(|value| value.eq_ignore_ascii_case(&id));
    }
    association(ext, ASSOCSTR_PROGID).is_some_and(|value| {
        value.eq_ignore_ascii_case(PROGID)
            || value.eq_ignore_ascii_case(r"Applications\QingBox.exe")
    })
}

fn foreground() -> HWND {
    // SAFETY: borrowed handle, checked again before each navigation.
    unsafe { GetForegroundWindow() }
}

fn class_is(window: HWND, expected: &str) -> bool {
    let mut buf = [0; 64];
    // SAFETY: GetClassNameW bounds its write to the supplied slice.
    let len = unsafe { GetClassNameW(window, &mut buf) };
    buf[..len as usize]
        .iter()
        .copied()
        .eq(expected.encode_utf16())
}

fn is_windows_process(pid: u32, relative: &str) -> bool {
    let mut root = [0; 512];
    let mut path = [0; 1024];
    let mut len = path.len() as u32;
    // SAFETY: both lengths are in UTF-16 units. The query handle is closed on every path.
    unsafe {
        let n = GetSystemWindowsDirectoryW(Some(&mut root)) as usize;
        if n == 0 || n >= root.len() {
            return false;
        }
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let result = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(handle);
        let expected = PathBuf::from(String::from_utf16_lossy(&root[..n])).join(relative);
        result.is_ok()
            && String::from_utf16_lossy(&path[..len as usize])
                .eq_ignore_ascii_case(&expected.to_string_lossy())
    }
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: constructed on this thread only after successful CoInitializeEx.
        unsafe { CoUninitialize() };
    }
}

struct Page {
    window: HWND,
    automation: IUIAutomation,
    viewer: Option<IUIAutomationElement>,
    list: IUIAutomationElement,
    pid: i32,
}

fn find(
    automation: &IUIAutomation,
    parent: &IUIAutomationElement,
    property: UIA_PROPERTY_ID,
    value: &str,
) -> Option<IUIAutomationElement> {
    // SAFETY: the variant and condition live through the calls on the owning COM thread.
    unsafe {
        let condition = automation
            .CreatePropertyCondition(property, &VARIANT::from(value))
            .ok()?;
        parent.FindFirst(TreeScope_Descendants, &condition).ok()
    }
}

impl Page {
    fn current(automation: &IUIAutomation) -> Option<Self> {
        let window = foreground();
        if !class_is(window, "ApplicationFrameWindow")
            && !class_is(window, "Windows.UI.Core.CoreWindow")
        {
            return None;
        }
        // SAFETY: all UI Automation objects stay local to this worker apartment.
        unsafe {
            let root = automation.ElementFromHandle(window).ok()?;
            let list = find(
                automation,
                &root,
                UIA_AutomationIdPropertyId,
                "SystemSettings_DefaultApps_DefaultApplicationAssociations_ListView",
            )?;
            let pid = list.CurrentProcessId().ok()?;
            if !is_windows_process(pid as u32, r"ImmersiveControlPanel\SystemSettings.exe")
                || find(automation, &root, UIA_NamePropertyId, "QingBox")?
                    .CurrentProcessId()
                    .ok()?
                    != pid
            {
                return None;
            }
            // Some builds expose scrolling on the list itself, others on an
            // ancestor viewer. Never scroll a different viewer in Settings.
            let walker = automation.ControlViewWalker().ok()?;
            let mut parent = list.clone();
            let mut viewer = None;
            for _ in 0..16 {
                if parent.CurrentProcessId().ok()? != pid {
                    break;
                }
                if let Ok(scroll) =
                    parent.GetCurrentPatternAs::<IUIAutomationScrollPattern>(UIA_ScrollPatternId)
                    && scroll
                        .CurrentVerticallyScrollable()
                        .is_ok_and(|v| v.as_bool())
                {
                    viewer = Some(parent);
                    break;
                }
                let Ok(next) = walker.GetParentElement(&parent) else {
                    break;
                };
                parent = next;
            }
            Some(Self {
                window,
                automation: automation.clone(),
                viewer,
                list,
                pid,
            })
        }
    }

    fn button(&self, ext: &str) -> Option<IUIAutomationInvokePattern> {
        let prefix = format!("SystemSettings_DefaultApps_App_User_QingBox.{ext}");
        let row = ["DefaultAssociation", "ChooseDefault"]
            .into_iter()
            .find_map(|kind| {
                find(
                    &self.automation,
                    &self.list,
                    UIA_AutomationIdPropertyId,
                    &format!("{prefix}{kind}_ButtonEntityItem"),
                )
            })?;
        // SAFETY: stay within the exact format row. Accept a renamed child
        // button only if the row exposes a single button with the right name.
        unsafe {
            if row.CurrentProcessId().ok()? != self.pid {
                return None;
            }
            let condition = self
                .automation
                .CreatePropertyCondition(
                    UIA_ControlTypePropertyId,
                    &VARIANT::from(UIA_ButtonControlTypeId.0),
                )
                .ok()?;
            let buttons = row.FindAll(TreeScope_Descendants, &condition).ok()?;
            let button = match buttons.Length().ok()? {
                1 => buttons.GetElement(0).ok()?,
                _ => return None,
            };
            if button.CurrentProcessId().ok()? != self.pid
                || !button.CurrentIsEnabled().ok()?.as_bool()
                || !matches_row(&button.CurrentName().ok()?.to_string(), ext)
            {
                return None;
            }
            button.GetCurrentPatternAs(UIA_InvokePatternId).ok()
        }
    }

    fn resolve(
        &self,
        ext: &str,
        stop: &AtomicBool,
        timing: &Timing,
    ) -> Result<IUIAutomationInvokePattern, Interrupted> {
        let start = Instant::now();
        let mut scrolled = false;
        loop {
            if cancelled(stop) || foreground() != self.window {
                return Err(Interrupted::Focus);
            }
            if let Some(button) = self.button(ext) {
                return Ok(button);
            }
            if start.elapsed() >= timing.timeout(2_000) {
                return Err(if self.same_page() {
                    Interrupted::MissingRow
                } else {
                    Interrupted::Settings
                });
            }
            if !scrolled && let Some(viewer) = &self.viewer {
                // The estimate merely reveals virtualized rows. An exact ID and
                // extension match is still required before any invocation.
                let rank = super::EXTENSIONS.iter().filter(|&&item| item < ext).count();
                let percent = 100. * rank as f64 / (super::EXTENSIONS.len() - 1) as f64;
                // SAFETY: this is a scrollable ancestor in the verified application page.
                unsafe {
                    let _ = viewer
                        .GetCurrentPatternAs::<IUIAutomationScrollPattern>(UIA_ScrollPatternId)
                        .and_then(|pattern| pattern.SetScrollPercent(-1., percent));
                }
                scrolled = true;
            }
            thread::sleep(timing.poll());
        }
    }

    fn same_page(&self) -> bool {
        Self::current(&self.automation)
            .is_some_and(|page| page.window == self.window && page.pid == self.pid)
    }

    // Invoke returns before the picker has finished writing the association.
    // Don't query the shell or start another picker while this transition is in progress.
    fn wait_for_return(
        &self,
        picker: HWND,
        stop: &AtomicBool,
        confirmation: Confirmation,
        timing: &Timing,
    ) -> Result<(), Interrupted> {
        let timeout = match confirmation {
            Confirmation::Batch => timing.timeout(8_000),
            Confirmation::InSettings => Duration::from_secs(120),
        };
        let start = Instant::now();
        let mut returned = None;
        while start.elapsed() < timeout {
            let front = foreground();
            if cancelled(stop) || (!front.is_invalid() && front != picker && front != self.window) {
                return Err(Interrupted::Focus);
            }
            // SAFETY: IsWindowVisible accepts a borrowed, possibly already destroyed HWND.
            if front == self.window && !unsafe { IsWindowVisible(picker) }.as_bool() {
                let since = returned.get_or_insert_with(Instant::now);
                if since.elapsed() >= timing.settle() && self.same_page() {
                    return Ok(());
                }
            } else {
                returned = None;
            }
            thread::sleep(timing.poll());
        }
        Err(Interrupted::Return)
    }
}

// Strip bidi layout marks, never letters, digits or parts of the suffix.
fn without_bidi(text: &str) -> String {
    text.chars().filter(|c| !matches!(c,
        '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
    )).collect()
}

fn matches_row(label: &str, ext: &str) -> bool {
    let name = without_bidi(label);
    name.trim_start()
        .split(|c: char| {
            c.is_whitespace() || matches!(c, ',' | '，' | '、' | '،' | ':' | '：' | ';' | '；')
        })
        .next()
        .and_then(|token| token.strip_prefix('.'))
        .is_some_and(|suffix| suffix.eq_ignore_ascii_case(ext))
}

fn automation() -> Result<(Apartment, IUIAutomation), Interrupted> {
    // SAFETY: CoUninitialize is balanced by Apartment on the calling thread.
    if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_err() {
        return Err(Interrupted::Automation);
    }
    let apartment = Apartment;
    // SAFETY: use the system COM object in this initialized worker only.
    let automation =
        unsafe { CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
            .map_err(|_| Interrupted::Automation)?;
    Ok((apartment, automation))
}

/// One user-initiated batch stays on the same Settings window and process.
#[derive(Default)]
pub struct Session {
    owner: Option<(HWND, i32)>,
    timing: Timing,
}

impl Session {
    pub fn verification_timeout(&self) -> Duration {
        self.timing.timeout(5_500)
    }

    pub fn associate(
        &mut self,
        ext: &str,
        stop: &AtomicBool,
        confirmation: Confirmation,
    ) -> Result<(), Interrupted> {
        if !super::EXTENSIONS.contains(&ext) || cancelled(stop) || super::is_packaged() {
            return Err(Interrupted::Stopped);
        }
        let (_apartment, automation) = automation()?;
        let start = Instant::now();
        let page = loop {
            if cancelled(stop) {
                return Err(Interrupted::Stopped);
            }
            if self.owner.is_some_and(|(w, _)| w != foreground()) {
                return Err(Interrupted::Focus);
            }
            if start.elapsed()
                > self
                    .timing
                    .timeout(if self.owner.is_none() { 15_000 } else { 3_000 })
            {
                return Err(Interrupted::Settings);
            }
            if let Some(page) = Page::current(&automation) {
                let owner = (page.window, page.pid);
                if self.owner.is_some_and(|previous| previous != owner) {
                    return Err(Interrupted::Focus);
                }
                self.owner = Some(owner);
                break page;
            }
            thread::sleep(self.timing.poll());
        };
        self.timing.observe(start.elapsed());
        let button = page.resolve(ext, stop, &self.timing)?;
        if cancelled(stop) || page.window != foreground() {
            return Err(Interrupted::Focus);
        }
        // SAFETY: the resolved button belongs to the exact format on the active page.
        unsafe { button.Invoke() }.map_err(|_| Interrupted::Settings)?;
        let opened = Instant::now();
        while !cancelled(stop) && opened.elapsed() < self.timing.timeout(8_000) {
            let window = foreground();
            if class_is(window, "Open With") {
                self.timing.observe(opened.elapsed());
                let result =
                    picker::choose(&automation, window, ext, stop, confirmation, &self.timing);
                if matches!(result, Ok(()) | Err(Interrupted::Unconfirmed)) {
                    page.wait_for_return(window, stop, confirmation, &self.timing)?;
                }
                return result;
            }
            if !window.is_invalid() && window != page.window {
                return Err(Interrupted::Focus);
            }
            thread::sleep(self.timing.poll());
        }
        Err(Interrupted::Picker)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn localized_row_labels_keep_exact_extension_boundaries() {
        for label in [
            ".xz, QingBox",
            ".XZ，轻匣",
            ".xz、アプリ",
            ".xz",
            "\u{200f}.xz\u{200f}، تطبيق",
            ".xz\nQingBox",
        ] {
            assert!(matches_row(label, "xz"), "{label}");
        }
        for label in [
            ".xz2", ".xz.exe", ".txz", ".xz-foo", "foo.xz", ".tar.xz", "xz",
        ] {
            assert!(!matches_row(label, "xz"), "{label}");
        }
    }

    #[test]
    #[ignore = "Requires the QingBox per-app Settings page in front. Only scrolls and reads controls."]
    fn inspect_settings_rows() {
        let (_apartment, automation) = automation().unwrap();
        let page = Page::current(&automation).expect("QingBox settings page");
        let stop = AtomicBool::new(false);
        for &ext in super::super::EXTENSIONS {
            page.resolve(ext, &stop, &Timing::default())
                .unwrap_or_else(|e| panic!("{ext}: {e:?}"));
        }
    }
}
