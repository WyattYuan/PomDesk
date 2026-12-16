use super::*;

const FIRST: i32 = 101;

/// Use explicit verbs for file operations. Escape, close and dialog errors
/// cancel the operation; no file operation is bound to a default Enter.
pub(crate) unsafe fn choose(
    owner: HWND,
    title: &str,
    heading: &str,
    detail: &str,
    actions: &[&str],
) -> Option<usize> {
    show(owner, title, heading, detail, actions, None).unwrap_or(None)
}

unsafe fn show(
    owner: HWND,
    title: &str,
    heading: &str,
    detail: &str,
    actions: &[&str],
    callback: Option<(PFTASKDIALOGCALLBACK, isize)>,
) -> Result<Option<usize>> {
    let title = HSTRING::from(title);
    let heading = HSTRING::from(heading);
    let detail = HSTRING::from(detail);
    let labels: Vec<HSTRING> = actions.iter().map(|s| HSTRING::from(*s)).collect();
    let buttons: Vec<_> = labels
        .iter()
        .enumerate()
        .map(|(i, label)| TASKDIALOG_BUTTON {
            nButtonID: FIRST + i as i32,
            pszButtonText: PCWSTR(label.as_ptr()),
        })
        .collect();
    let (handler, data) = callback.unwrap_or_default();
    let config = TASKDIALOGCONFIG {
        cbSize: std::mem::size_of::<TASKDIALOGCONFIG>() as u32,
        hwndParent: owner,
        dwFlags: TDF_ALLOW_DIALOG_CANCELLATION | TDF_USE_COMMAND_LINKS,
        dwCommonButtons: TDCBF_CANCEL_BUTTON,
        pszWindowTitle: PCWSTR(title.as_ptr()),
        pszMainInstruction: PCWSTR(heading.as_ptr()),
        pszContent: PCWSTR(detail.as_ptr()),
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        nDefaultButton: IDCANCEL.0,
        pfCallback: handler,
        lpCallbackData: data,
        ..Default::default()
    };
    let mut selected = IDCANCEL.0;
    // All strings and button storage remain alive throughout the modal call.
    TaskDialogIndirect(&config, Some(&mut selected), None, None)?;
    Ok(usize::try_from(selected - FIRST)
        .ok()
        .filter(|i| *i < labels.len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::StationsAndDesktops::*;

    unsafe extern "system" fn choose_button(
        h: HWND,
        event: TASKDIALOG_NOTIFICATIONS,
        _: WPARAM,
        _: LPARAM,
        id: isize,
    ) -> HRESULT {
        if event == TDN_CREATED {
            let _ = PostMessageW(
                Some(h),
                TDM_CLICK_BUTTON.0 as u32,
                WPARAM(id as usize),
                LPARAM(0),
            );
        }
        S_OK
    }

    #[test]
    fn command_links_return_explicit_choice_or_cancel() {
        // TaskDialog may leave framework threads bound to the desktop.
        // Run the dialogs in a child process and release our own desktop
        // handle only after the process has exited. Never call SwitchDesktop.
        const CHILD: &str = "POMDESK_DIALOG_TEST_PARENT";
        let access = DESKTOP_CREATEWINDOW.0
            | DESKTOP_CREATEMENU.0
            | DESKTOP_READOBJECTS.0
            | DESKTOP_WRITEOBJECTS.0;
        let parent = std::env::var(CHILD).ok().map(|s| s.parse::<u32>().unwrap());
        let name = HSTRING::from(format!(
            "PomDesk-dialog-test-{}",
            parent.unwrap_or_else(std::process::id)
        ));
        unsafe {
            if parent.is_none() {
                let desktop = CreateDesktopW(
                    &name,
                    PCWSTR::null(),
                    None,
                    DESKTOP_CONTROL_FLAGS::default(),
                    access,
                    None,
                )
                .unwrap();
                let output = std::process::Command::new(std::env::current_exe().unwrap())
                    .arg("--exact")
                    .arg(std::thread::current().name().unwrap())
                    .env(CHILD, std::process::id().to_string())
                    .output();
                CloseDesktop(desktop).unwrap();
                let output = output.unwrap();
                let report = String::from_utf8_lossy(&output.stdout);
                assert!(
                    output.status.success() && report.contains("1 passed"),
                    "{report}\n{}",
                    String::from_utf8_lossy(&output.stderr)
                );
                return;
            }
            let desktop =
                OpenDesktopW(&name, DESKTOP_CONTROL_FLAGS::default(), false, access).unwrap();
            SetThreadDesktop(desktop).unwrap();
            for (button, choice) in [(FIRST, Some(0)), (FIRST + 1, Some(1)), (IDCANCEL.0, None)] {
                let result = show(
                    HWND::default(),
                    "文件名冲突",
                    "如何处理重名项目？",
                    "示例.txt",
                    &["保留两份\n自动添加序号", "跳过重名项目"],
                    Some((Some(choose_button), button as isize)),
                )
                .unwrap();
                assert_eq!(result, choice);
            }
        }
    }
}
