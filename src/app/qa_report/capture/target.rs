use anyhow::{Context as _, Result, ensure};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Target {
    pub id: u32,
    pub pid: i32,
}

pub(crate) struct WindowIdentity {
    pub target: Target,
    pub process_group: i32,
    pub layer: isize,
}

pub(crate) fn select_window<T>(
    windows: impl IntoIterator<Item = (WindowIdentity, T)>,
    groups: &[i32],
    pinned: Option<Target>,
) -> Result<(Target, T)> {
    let mut eligible = windows.into_iter().filter(|(window, _)| {
        window.layer == 0
            && window.process_group > 0
            && groups.contains(&window.process_group)
            && pinned.is_none_or(|selected| window.target == selected)
    });
    let (window, source) = eligible
        .next()
        .context("The tested window is unavailable for capture.")?;
    ensure!(
        eligible.next().is_none(),
        "Keep only one tested window open to start capture."
    );
    Ok((window.target, source))
}

#[cfg(test)]
mod logic_tests {
    use super::*;

    #[test]
    fn capture_rejects_other_windows_and_recording_never_switches_targets() -> Result<()> {
        let tested = Target { id: 1, pid: 30 };
        let another = Target { id: 2, pid: 30 };
        let browser = Target { id: 3, pid: 42 };
        let overlay = Target { id: 4, pid: 30 };
        let window = |target, process_group, layer| {
            (
                WindowIdentity {
                    target,
                    process_group,
                    layer,
                },
                (),
            )
        };
        let (selected, ()) = select_window(
            [
                window(browser, 42, 0),
                window(overlay, 20, 3),
                window(tested, 20, 0),
            ],
            &[20],
            None,
        )?;
        assert_eq!(selected, tested);
        assert!(select_window([window(another, 20, 0)], &[20], Some(tested)).is_err());
        assert!(select_window([window(browser, 42, 0)], &[20], None).is_err());
        assert!(
            select_window(
                [window(tested, 20, 0), window(another, 20, 0),],
                &[20],
                None
            )
            .is_err()
        );
        Ok(())
    }
}
