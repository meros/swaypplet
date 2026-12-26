//! Dims the screen's backlight and brings back the level it had before.
//!
//! The level before is kept in a file, because the idle manager can restart
//! while the screen is dim: an update restarts it, and a computer that shuts
//! down while dim starts dim again. The file holds the dimmed level too. If
//! the screen has another level when it is time to go back, somebody set it
//! meanwhile, and it stays.

use std::path::PathBuf;
use std::process::Command;

use posture_base_core::fs::write_atomic;

/// What the backlight shall do. The rules (`policy`) say which.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Light {
    /// Down to this percentage. A screen that is darker already stays.
    Dim(u8),
    /// Back to the level before the dimming, if the screen is still dim.
    Restore,
}

/// A backlight as the kernel counts it: `level` of `max` steps.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Reading {
    device: String,
    level: u32,
    max: u32,
}

/// The way to the hardware, so that a test can bring its own.
pub(crate) trait Panel {
    /// `device`, or the first backlight. `None` when there is none.
    fn read(&self, device: Option<&str>) -> Option<Reading>;
    fn set(&self, device: &str, level: u32) -> Result<(), String>;
}

/// The computer's own, through `brightnessctl`: logind lets the session of
/// the user set a backlight that the user may not write.
pub(crate) struct Brightnessctl;

impl Panel for Brightnessctl {
    fn read(&self, device: Option<&str>) -> Option<Reading> {
        // The class: without a backlight it would take the first light it
        // finds, such as a keyboard's Scroll Lock.
        let mut cmd = Command::new("brightnessctl");
        cmd.args(["--class=backlight", "-m"]);
        if let Some(device) = device {
            cmd.arg(format!("--device={device}"));
        }
        let out = cmd.arg("info").output().ok()?;
        parse(&String::from_utf8_lossy(&out.stdout))
    }

    fn set(&self, device: &str, level: u32) -> Result<(), String> {
        let status = Command::new("brightnessctl")
            .args(["--class=backlight", "-q"])
            .arg(format!("--device={device}"))
            .args(["set", &level.to_string()])
            .status()
            .map_err(|e| format!("brightnessctl failed to spawn: {e}"))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("brightnessctl exited {status}"))
        }
    }
}

/// `brightnessctl -m` answers `device,class,level,percent,max`.
fn parse(answer: &str) -> Option<Reading> {
    let mut fields = answer.lines().next()?.split(',');
    let device = fields.next()?.to_string();
    let level = fields.nth(1)?.parse().ok()?;
    let max = fields.nth(1)?.parse().ok()?;
    Some(Reading { device, level, max })
}

/// A dimming that has not been taken back.
#[derive(Clone, PartialEq, Eq, Debug)]
struct Dimmed {
    device: String,
    before: u32,
    level: u32,
}

impl Dimmed {
    fn to_line(&self) -> String {
        format!("{} {} {}\n", self.device, self.before, self.level)
    }

    fn from_line(line: &str) -> Option<Self> {
        let mut words = line.split_whitespace();
        Some(Dimmed {
            device: words.next()?.to_string(),
            before: words.next()?.parse().ok()?,
            level: words.next()?.parse().ok()?,
        })
    }

    /// The screen still has the level the dimming gave it.
    fn holds(&self, now: &Reading) -> bool {
        now.device == self.device && now.level == self.level
    }
}

pub(crate) struct Backlight<P> {
    panel: P,
    file: PathBuf,
    dimmed: Option<Dimmed>,
}

impl<P: Panel> Backlight<P> {
    /// Reads what an earlier idle manager left in `file`.
    pub(crate) fn new(panel: P, file: PathBuf) -> Self {
        let dimmed = std::fs::read_to_string(&file)
            .ok()
            .and_then(|line| Dimmed::from_line(&line));
        Backlight {
            panel,
            file,
            dimmed,
        }
    }

    /// Do it, and say in a few words what was done.
    pub(crate) fn apply(&mut self, light: Light) -> Result<String, String> {
        match light {
            Light::Dim(percent) => self.dim(percent),
            Light::Restore => self.restore(),
        }
    }

    fn dim(&mut self, percent: u8) -> Result<String, String> {
        let Some(now) = self.panel.read(None) else {
            return Ok("no backlight".into());
        };
        let still_dim = self.dimmed.as_ref().filter(|d| d.holds(&now));
        // Dim already, by a manager that restarted: `now` is not the level
        // to come back to.
        let before = still_dim.map_or(now.level, |d| d.before);
        let target = percent_of(percent, now.max);
        if now.level <= target {
            if still_dim.is_none() {
                self.remember(None);
            }
            return Ok(format!("{} of {} is dim enough", now.level, now.max));
        }
        let mut dimmed = Dimmed {
            device: now.device,
            before,
            level: target,
        };
        // First the file: a crash after it leaves a bright screen and a file
        // that no longer fits, which is harmless.
        self.remember(Some(dimmed.clone()));
        self.panel.set(&dimmed.device, target)?;
        // A driver may round to a step of its own.
        if let Some(got) = self.panel.read(Some(&dimmed.device))
            && got.level != target
        {
            dimmed.level = got.level;
            self.remember(Some(dimmed));
        }
        Ok(format!("{} -> {target} of {}", now.level, now.max))
    }

    fn restore(&mut self) -> Result<String, String> {
        let Some(dimmed) = self.dimmed.clone() else {
            return Ok("was not dimmed".into());
        };
        let Some(now) = self.panel.read(Some(&dimmed.device)) else {
            // Kept: the backlight may be back the next time.
            return Err(format!("no answer from {}", dimmed.device));
        };
        if !dimmed.holds(&now) {
            self.remember(None);
            return Ok(format!("{} was set meanwhile, it stays", now.level));
        }
        self.panel.set(&dimmed.device, dimmed.before)?;
        self.remember(None);
        Ok(format!("{} -> {} of {}", now.level, dimmed.before, now.max))
    }

    fn remember(&mut self, dimmed: Option<Dimmed>) {
        let saved = match &dimmed {
            Some(d) => write_atomic(&self.file, d.to_line()),
            None => match std::fs::remove_file(&self.file) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                other => other,
            },
        };
        if let Err(e) = saved {
            log::warn!("backlight: {}: {e}", self.file.display());
        }
        self.dimmed = dimmed;
    }
}

/// Never zero, which turns some screens off.
fn percent_of(percent: u8, max: u32) -> u32 {
    let level = (u64::from(max) * u64::from(percent) + 50) / 100;
    u32::try_from(level).unwrap_or(max).clamp(1, max.max(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    /// A screen of 1000 levels that rounds down to `step`.
    #[derive(Clone)]
    struct Fake {
        level: Rc<Cell<u32>>,
        step: u32,
    }

    impl Fake {
        fn at(level: u32) -> Self {
            Fake {
                level: Rc::new(Cell::new(level)),
                step: 1,
            }
        }
    }

    impl Panel for Fake {
        fn read(&self, _device: Option<&str>) -> Option<Reading> {
            Some(Reading {
                device: "panel".into(),
                level: self.level.get(),
                max: 1000,
            })
        }
        fn set(&self, _device: &str, level: u32) -> Result<(), String> {
            self.level.set(level / self.step * self.step);
            Ok(())
        }
    }

    fn file(name: &str) -> PathBuf {
        let file = std::env::temp_dir().join(format!("posture-dim-{}-{name}", std::process::id()));
        let _ = std::fs::remove_file(&file);
        file
    }

    #[test]
    fn the_level_before_the_dimming_comes_back() {
        let (panel, file) = (Fake::at(400), file("back"));
        let mut light = Backlight::new(panel.clone(), file.clone());
        light.apply(Light::Dim(10)).unwrap();
        assert_eq!(panel.level.get(), 100);
        light.apply(Light::Restore).unwrap();
        assert_eq!(panel.level.get(), 400);
        assert!(!file.exists());
    }

    #[test]
    fn a_restart_while_dim_still_knows_the_level() {
        let (panel, file) = (Fake::at(400), file("restart"));
        Backlight::new(panel.clone(), file.clone())
            .apply(Light::Dim(10))
            .unwrap();
        // Dimmed further by the next one, which never saw 400.
        Backlight::new(panel.clone(), file.clone())
            .apply(Light::Dim(5))
            .unwrap();
        assert_eq!(panel.level.get(), 50);
        // Asked to dim a screen that is dim: the memory stays.
        Backlight::new(panel.clone(), file.clone())
            .apply(Light::Dim(10))
            .unwrap();
        Backlight::new(panel.clone(), file)
            .apply(Light::Restore)
            .unwrap();
        assert_eq!(panel.level.get(), 400);
    }

    #[test]
    fn a_level_set_while_dim_stays() {
        let (panel, file) = (Fake::at(400), file("meanwhile"));
        let mut light = Backlight::new(panel.clone(), file.clone());
        light.apply(Light::Dim(10)).unwrap();
        panel.level.set(700);
        light.apply(Light::Restore).unwrap();
        assert_eq!(panel.level.get(), 700);
        assert!(!file.exists());
        // And it is the level the next dimming comes back to.
        light.apply(Light::Dim(10)).unwrap();
        light.apply(Light::Restore).unwrap();
        assert_eq!(panel.level.get(), 700);
    }

    #[test]
    fn a_restore_without_a_dimming_changes_nothing() {
        let (panel, file) = (Fake::at(400), file("nothing"));
        let mut light = Backlight::new(panel.clone(), file);
        light.apply(Light::Restore).unwrap();
        assert_eq!(panel.level.get(), 400);
    }

    #[test]
    fn a_dark_screen_is_not_made_brighter() {
        let (panel, file) = (Fake::at(50), file("dark"));
        let mut light = Backlight::new(panel.clone(), file);
        light.apply(Light::Dim(10)).unwrap();
        assert_eq!(panel.level.get(), 50);
        light.apply(Light::Restore).unwrap();
        assert_eq!(panel.level.get(), 50);
    }

    #[test]
    fn a_driver_that_rounds_is_not_taken_for_a_person() {
        let mut panel = Fake::at(400);
        panel.step = 40;
        let mut light = Backlight::new(panel.clone(), file("rounds"));
        light.apply(Light::Dim(10)).unwrap();
        assert_eq!(panel.level.get(), 80);
        light.apply(Light::Restore).unwrap();
        assert_eq!(panel.level.get(), 400);
    }

    #[test]
    fn brightnessctls_answer_is_read() {
        let read = parse("intel_backlight,backlight,50,10%,496\n").unwrap();
        assert_eq!(
            (read.device.as_str(), read.level, read.max),
            ("intel_backlight", 50, 496)
        );
        assert_eq!(parse(""), None);
        assert_eq!(percent_of(10, 496), 50);
        assert_eq!(percent_of(0, 496), 1);
    }
}
