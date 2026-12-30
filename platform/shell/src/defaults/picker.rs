//! Match the Settings-only picker by process, exact extension, control IDs and
//! a unique application label. Never send global clicks or keyboard shortcuts.
use super::*;
use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

fn matches_header(title: &str, ext: &str) -> bool {
    // ".tbz" must not match ".tbz2", or ".gz" match ".tar.gz".
    let title = without_bidi(title);
    let mut tokens = title
        .split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')))
        .filter(|word| word.starts_with('.') && word.len() > 1);
    tokens
        .next()
        .is_some_and(|s| s[1..].eq_ignore_ascii_case(ext))
        && tokens.next().is_none()
}

struct Picker {
    window: HWND,
    pid: u32,
    header: IUIAutomationElement,
    list: IUIAutomationElement,
    action: IUIAutomationElement,
}

impl Picker {
    fn locate(automation: &IUIAutomation, window: HWND) -> Option<Self> {
        let mut pid = 0;
        // SAFETY: the window is borrowed and pid points to writable memory.
        unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
        if !is_windows_process(pid, r"System32\OpenWith.exe") {
            return None;
        }
        // SAFETY: all UIA interfaces remain on this COM-initialized thread.
        let root = unsafe { automation.ElementFromHandle(window) }.ok()?;
        let control = |id: &str, kind| {
            let el = find(automation, &root, UIA_AutomationIdPropertyId, id)?;
            // SAFETY: stale or unexpected providers are rejected.
            unsafe {
                (el.CurrentProcessId().ok()? as u32 == pid && el.CurrentControlType().ok()? == kind)
                    .then_some(el)
            }
        };
        Some(Self {
            window,
            pid,
            header: control("HeaderTextBlock", UIA_TextControlTypeId)?,
            list: control("OpenWith_GroupedAppList", UIA_ListControlTypeId)?,
            action: control("OpenWith_SingleButton", UIA_ButtonControlTypeId)?,
        })
    }

    fn active(&self, ext: &str, stop: &AtomicBool) -> bool {
        // SAFETY: only inspect the live window and its original UIA elements.
        unsafe {
            !cancelled(stop)
                && foreground() == self.window
                && class_is(self.window, "Open With")
                && IsWindowVisible(self.window).as_bool()
                && self
                    .header
                    .CurrentName()
                    .is_ok_and(|name| matches_header(&name.to_string(), ext))
        }
    }

    fn candidate(&self, automation: &IUIAutomation) -> Option<IUIAutomationElement> {
        // ListItem names can contain localized badges. Resolve the exact child
        // text, then walk only as far as its containing item in the app list.
        // SAFETY: all references are kept alive through the UIA calls.
        unsafe {
            let cond = automation
                .CreatePropertyCondition(UIA_NamePropertyId, &VARIANT::from(APP_NAME))
                .ok()?;
            let matches = self.list.FindAll(TreeScope_Descendants, &cond).ok()?;
            let mut label = None;
            for i in 0..matches.Length().ok()? {
                let el = matches.GetElement(i).ok()?;
                if el.CurrentControlType().ok()? == UIA_TextControlTypeId
                    && label.replace(el).is_some()
                {
                    return None;
                }
            }
            let mut el = label?;
            let walker = automation.ControlViewWalker().ok()?;
            for _ in 0..4 {
                el = walker.GetParentElement(&el).ok()?;
                if el.CurrentProcessId().ok()? as u32 != self.pid {
                    return None;
                }
                let kind = el.CurrentControlType().ok()?;
                if kind == UIA_ListItemControlTypeId {
                    return el.CurrentIsEnabled().ok()?.as_bool().then_some(el);
                }
                if kind == UIA_ListControlTypeId {
                    return None;
                }
            }
            None
        }
    }

    fn apply(
        &self,
        automation: &IUIAutomation,
        ext: &str,
        stop: &AtomicBool,
        confirmation: Confirmation,
        timing: &Timing,
    ) -> Result<(), Interrupted> {
        let row = self.candidate(automation).ok_or(Interrupted::Choice)?;
        // SAFETY: the item and button were resolved within one trusted picker.
        // Verify the exact selected item and active extension again before submission.
        unsafe {
            let item: IUIAutomationSelectionItemPattern = row
                .GetCurrentPatternAs(UIA_SelectionItemPatternId)
                .map_err(|_| Interrupted::Choice)?;
            if !self.active(ext, stop) {
                return Err(Interrupted::Stopped);
            }
            item.Select().map_err(|_| Interrupted::Choice)?;
            let started = Instant::now();
            while started.elapsed() < timing.timeout(2_500) {
                if !self.active(ext, stop) {
                    return Err(Interrupted::Stopped);
                }
                if item.CurrentIsSelected().is_ok_and(|v| v.as_bool())
                    && self.action.CurrentIsEnabled().is_ok_and(|v| v.as_bool())
                    && self.action.CurrentIsOffscreen().is_ok_and(|v| !v.as_bool())
                {
                    let selected = self.candidate(automation).ok_or(Interrupted::Choice)?;
                    if !automation
                        .CompareElements(&row, &selected)
                        .is_ok_and(|v| v.as_bool())
                        || !item.CurrentIsSelected().is_ok_and(|v| v.as_bool())
                        || !self.active(ext, stop)
                    {
                        return Err(Interrupted::Stopped);
                    }
                    if confirmation == Confirmation::InSettings {
                        return Ok(());
                    }
                    let action: IUIAutomationInvokePattern = self
                        .action
                        .GetCurrentPatternAs(UIA_InvokePatternId)
                        .map_err(|_| Interrupted::Picker)?;
                    if !self.active(ext, stop)
                        || !item.CurrentIsSelected().is_ok_and(|v| v.as_bool())
                    {
                        return Err(Interrupted::Stopped);
                    }
                    return action.Invoke().map_err(|_| Interrupted::Unconfirmed);
                }
                thread::sleep(timing.poll());
            }
        }
        Err(Interrupted::Choice)
    }
}

pub(super) fn choose(
    automation: &IUIAutomation,
    window: HWND,
    ext: &str,
    stop: &AtomicBool,
    confirmation: Confirmation,
    timing: &Timing,
) -> Result<(), Interrupted> {
    let start = Instant::now();
    let mut issue = Interrupted::Picker;
    while start.elapsed() < timing.timeout(5_000) {
        if cancelled(stop) || foreground() != window || !class_is(window, "Open With") {
            return Err(Interrupted::Focus);
        }
        if let Some(picker) = Picker::locate(automation, window)
            && picker.active(ext, stop)
        {
            issue = Interrupted::Choice;
            if picker.candidate(automation).is_some() {
                return picker.apply(automation, ext, stop, confirmation, timing);
            }
        }
        thread::sleep(timing.poll());
    }
    Err(issue)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "Read-only. Requires an already open .xz Settings picker in front."]
    fn inspect_existing_picker() {
        let (_apartment, automation) = automation().unwrap();
        let window = foreground();
        assert!(class_is(window, "Open With"));
        let picker = Picker::locate(&automation, window).expect("Windows Settings picker");
        let stop = AtomicBool::new(false);
        assert!(picker.active("xz", &stop));
        assert!(!picker.active("txz", &stop));
        assert!(picker.candidate(&automation).is_some());
    }

    #[test]
    fn recognizes_only_the_requested_extension() {
        assert!(matches_header("为 .tbz 文件选择默认应用", "tbz"));
        assert!(matches_header("Select a default app for .ZIP files", "zip"));
        assert!(matches_header("为 .001 文件选择默认应用", "001"));
        assert!(matches_header("「.zip」の既定のアプリを選択", "zip"));
        assert!(matches_header("اختر تطبيقًا لـ \u{200f}.ZIP\u{200f}", "zip"));
        assert!(matches_header(
            "Choisir une application pour « .zip »",
            "zip"
        ));
        for title in [
            "为 .tbz2 文件选择默认应用",
            "文件.tbz.exe",
            ".tbz .gz",
            "tbz",
            "",
        ] {
            assert!(!matches_header(title, "tbz"));
        }
        assert!(!matches_header(".tar.gz", "gz"));
    }
}
