//! Screens on and off, over the compositor's socket.
//!
//! Blocking, for a worker thread, and bounded: a compositor that is stuck
//! must not take the idle manager or the lock screen with it. A command
//! that got no answer in time may still have been carried out.

use std::time::Duration;

use swayipc::{Connection, Error, Output};

use super::ipc::connect_stream;

/// How long to wait for an answer. Powering a screen on takes a compositor
/// most of a second.
const PATIENCE: Duration = Duration::from_secs(3);

fn connect() -> Result<Connection, Error> {
    let stream = connect_stream()?;
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(PATIENCE))?;
    Ok(Connection::from(stream))
}

/// Every output on, or every output off.
pub fn set_all(on: bool) -> Result<(), String> {
    let word = if on { "on" } else { "off" };
    let cmd = format!("output * power {word}");
    connect()
        .and_then(|mut c| run(&mut c, &cmd))
        .map_err(|e| format!("`{cmd}`: {e}"))
}

/// On, the outputs that are off, and only those: an output command makes the
/// compositor configure its output again, lit or not, and this runs while
/// somebody moves the mouse over a lit lock screen.
pub fn wake() -> Result<(), String> {
    let mut c = connect().map_err(|e| e.to_string())?;
    let outputs = c.get_outputs().map_err(|e| format!("get_outputs: {e}"))?;
    let mut failure = Ok(());
    for name in dark(&outputs) {
        let cmd = format!("output \"{name}\" power on");
        // One that fails does not keep the others dark.
        if let Err(e) = run(&mut c, &cmd) {
            failure = Err(format!("`{cmd}`: {e}"));
        }
    }
    failure
}

fn run(c: &mut Connection, cmd: &str) -> Result<(), Error> {
    c.run_command(cmd)?.into_iter().collect()
}

/// The outputs in the layout whose power is off.
fn dark(outputs: &[Output]) -> impl Iterator<Item = &str> {
    outputs
        .iter()
        .filter(|o| o.active && !o.power)
        .map(|o| o.name.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_dark_output_of_the_layout_is_woken() {
        let output = |name: &str, active: bool, power: bool| -> Output {
            let rect = serde_json::json!({"x": 0, "y": 0, "width": 1, "height": 1});
            serde_json::from_value(serde_json::json!({
                "name": name, "active": active, "power": power, "rect": rect,
                "make": "", "model": "", "serial": "", "modes": [], "primary": false,
            }))
            .unwrap()
        };
        let outputs = [
            output("lit", true, true),
            output("dark", true, false),
            output("turned off in the layout", false, false),
        ];
        assert_eq!(dark(&outputs).collect::<Vec<_>>(), ["dark"]);
    }
}
