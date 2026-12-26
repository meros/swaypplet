# Poise and Posture together, on a computer that has seen neither: a NixOS VM
# with the two modules, sway as the old session, a login screen, and a user
# without any config. Every step is one from the two install guides, or a key
# that Posture ships. A picture of each step is in the result.
#
#   dev/pair-test.sh     (Poise is not an input of this flake)
{
  pkgs,
  posture,
  poise,
}:
let
  # An app that asks for a screen, as a browser does: what xdg-desktop-portal
  # answers, on its standard output.
  share = pkgs.writers.writePython3Bin "ask-to-share" {
    libraries = [ pkgs.python3Packages.dbus-fast ];
    flakeIgnore = [ "E501" ];
  } (builtins.readFile ./pair-test-share.py);
in
pkgs.testers.runNixOSTest {
  name = "poise-and-posture";
  # The login screen and the pictures are read.
  enableOCR = true;

  nodes.machine =
    { config, pkgs, ... }:
    {
      # ---- The two guides ----
      imports = [
        poise.nixosModules.default
        posture.nixosModules.default
      ];
      programs.poise.enable = true;
      programs.posture.enable = true;
      services.greetd = {
        enable = true;
        settings.default_session.command = "${pkgs.tuigreet}/bin/tuigreet --sessions ${config.services.displayManager.sessionData.desktops}/share/wayland-sessions";
      };

      # ---- The computer: what was there before, and a user ----
      programs.sway.enable = true;
      users.users.alice = {
        isNormalUser = true;
        extraGroups = [ "wheel" ];
        password = "correct horse";
      };
      # Something only an administrator may start.
      systemd.services.errand = {
        serviceConfig.Type = "oneshot";
        script = "touch /run/errand-done";
      };
      # A graphics card without 3D: Mesa draws on the processor.
      virtualisation = {
        memorySize = 4096;
        cores = 3;
        qemu.options = [ "-vga none -device virtio-gpu-pci" ];
      };
    };

  testScript = ''
    import contextlib
    import json
    import re
    import shlex

    UNITS = ["posture", "posture-idle", "posture-polkit-agent"]
    BUS = "XDG_RUNTIME_DIR=/run/user/1000 DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus"
    shots = 0


    def shot(name):
        """A picture of this step, in order."""
        global shots
        shots += 1
        machine.screenshot(f"{shots:02}-{name}")


    def alice(command):
        """A command as alice, with her session's bus."""
        return f"su alice -c {shlex.quote(BUS + ' ' + command)}"


    def in_session(command):
        """As a program of the session, which knows its compositor."""
        env = "export $(systemctl --user show-environment | grep -E '^(SWAYSOCK|WAYLAND_DISPLAY)=');"
        return f"su alice -c {shlex.quote(f'export {BUS}; {env} {command}')}"


    def until(what, ask, seconds=120):
        """Until `ask` gives (true, what it saw)."""
        seen = None
        for _ in range(seconds):
            done, seen = ask()
            if done:
                return
            machine.sleep(1)
        raise Exception(f"not {what}: {seen}")


    def layers():
        _, reply = machine.execute(in_session("poisectl -r poise_inspect_layers"))
        try:
            return json.loads(reply)
        except ValueError:
            return {"layers": [], "keyboard_focus_layer": None}


    def shows(name):
        def ask():
            now = [x["namespace"] for x in layers()["layers"] if x["mapped"] and x["visible"]]
            return name in now, now
        return ask


    def hides(name):
        def ask():
            there, now = shows(name)()
            return not there, now
        return ask


    def typing_in(name):
        def ask():
            now = layers()["keyboard_focus_layer"]
            return now == name, now
        return ask


    def host():
        _, reply = machine.execute(in_session("poise-host ctl status"))
        try:
            return json.loads(reply)
        except ValueError:
            return {}


    def locked(want):
        def ask():
            now = host()
            return now.get("locked") is want, now
        return ask


    def logged(unit, text, count=1):
        machine.wait_until_succeeds(
            f"test $(journalctl -b --no-pager -t {unit} | grep -c -- {shlex.quote(text)}) -ge {count}",
            timeout=120,
        )


    def log_in(session):
        """Choose the session, then name and password. `session` is a pattern
        for its name as the text recognition reads it."""
        machine.wait_for_text("Username", timeout=300)
        for _ in range(4):
            if re.search(session, machine.get_screen_text()):
                break
            machine.send_key("f3")
            machine.sleep(1)
            shot("choose-a-session")
            machine.send_key("down")
            machine.send_key("ret")
            machine.sleep(1)
        else:
            raise Exception(f"no session {session} to choose")
        machine.send_chars("alice\n")
        machine.wait_for_text("Password", timeout=120)
        shot("login")
        machine.send_chars("correct horse\n")


    def shell_runs():
        for unit in UNITS:
            machine.wait_until_succeeds(alice(f"systemctl --user is-active {unit}"), timeout=300)


    went_wrong = []


    @contextlib.contextmanager
    def step(name):
        """A subtest that lets the next ones run too when it fails: one run
        shows all that is wrong. The last line of the test fails then."""
        try:
            with subtest(name):
                yield
        except Exception as error:
            shot("wrong")
            went_wrong.append(f"{name}: {error}")


    machine.wait_for_unit("greetd.service")

    with subtest("a login to Poise brings up Posture"):
        log_in("Poise")
        shell_runs()
        until("the bar", shows("posture-bar"))
        logged("posture-polkit-agent", "polkit agent registered for session")
        machine.sleep(8)
        shot("first-screen")

    def terminals(number):
        machine.wait_until_succeeds(f"test $(pgrep -u alice -x foot | wc -l) = {number}", timeout=60)

    # First, while no terminal is open: with one, Return goes to its window.
    with step("Super+Space opens the launcher, and it starts a program"):
        machine.send_key("meta_l-spc")
        until("the launcher", typing_in("posture"))
        machine.sleep(3)
        shot("launcher")
        machine.send_chars("foot")
        # Return means what is on the screen: a slow machine first has to draw it.
        machine.wait_for_text("[Ff]oot", timeout=120)
        machine.sleep(3)
        shot("launcher-search")
        machine.send_key("ret")
        terminals(1)
        until("closed", hides("posture"))
        machine.sleep(3)
        shot("terminal")

    with step("Super+Return opens a terminal"):
        machine.send_key("meta_l-ret")
        terminals(2)
        machine.sleep(3)
        shot("two-terminals")

    with step("Super+F1 shows the keys"):
        machine.send_key("meta_l-f1")
        until("the keys", shows("posture-keybinds"))
        machine.sleep(3)
        shot("keys")
        # The sheet never takes the keyboard: its own key puts it away.
        machine.send_key("meta_l-f1")
        until("closed", hides("posture-keybinds"))

    with step("Super+Tab goes back to the workspace before"):
        def on_workspace(number):
            machine.wait_until_succeeds(
                in_session("poisectl -r -t get_workspaces")
                + f" | ${pkgs.jq}/bin/jq -e '.[] | select(.focused).num == {number}'",
                timeout=30,
            )

        machine.send_key("meta_l-2")
        on_workspace(2)
        machine.sleep(2)
        shot("empty-workspace")
        machine.send_key("meta_l-tab")
        on_workspace(1)

    with step("Print takes a picture"):
        machine.send_key("print")
        machine.sleep(4)
        shot("screenshot")
        # Return: the whole screen.
        machine.send_key("ret")
        machine.wait_until_succeeds("ls /home/alice/Pictures/Screenshots/screenshot-*.png", timeout=60)
        machine.sleep(1)
        shot("after-a-screenshot")

    with step("Super+Ctrl+L locks, and only the password opens it"):
        machine.send_key("meta_l-ctrl-l")
        until("locked", locked(True))
        machine.sleep(4)
        shot("locked")
        machine.send_chars("wrong\n")
        logged("posture-idle", "password attempt 1 failed")
        machine.sleep(1)
        shot("wrong-password")
        assert locked(True)()[0]
        machine.sleep(3)
        machine.send_chars("correct horse\n")
        until("unlocked", locked(False))
        machine.sleep(2)

    with step("a question for an administrator is one password dialog"):
        machine.succeed(in_session("poisectl exec systemctl start errand"))
        until("the dialog", typing_in("posture-polkit"))
        machine.sleep(3)
        shot("password-dialog")
        machine.send_chars("correct horse\n")
        machine.wait_for_file("/run/errand-done", timeout=60)
        until("closed", hides("posture-polkit"))

    with step("a program's notification shows"):
        machine.succeed(alice(
            "busctl --user call org.freedesktop.Notifications /org/freedesktop/Notifications"
            " org.freedesktop.Notifications Notify 'susssasa{sv}i' Mail 0 ''' 'New message'"
            " 'Lunch at noon?' 0 0 10000"
        ))
        until("the notification", shows("posture-notification"))
        machine.sleep(2)
        shot("notification")

    with step("an app that asks for the screen gets what is chosen"):
        machine.succeed(alice("${share}/bin/ask-to-share > /tmp/share.log 2>&1 &"))
        until("the chooser", typing_in("posture-launcher"), 90)
        machine.sleep(4)
        shot("share-chooser")
        machine.send_key("ret")
        machine.wait_until_succeeds("grep -E 'shared|refused|failed' /tmp/share.log", timeout=60)
        shot("sharing")
        said = machine.succeed("cat /tmp/share.log")
        assert "shared" in said, said

    with step("Poise is replaced, and Posture stays and sets up its glass again"):
        def main_pid():
            return machine.succeed(alice("systemctl --user show posture -P MainPID")).strip()

        def glass():
            reply = machine.succeed(in_session("poisectl -r poise_inspect_glass"))
            return json.loads(reply)["layer_effects"].get("posture-bar", {}).get("liquid_glass")

        before = main_pid()
        assert glass(), "no glass on the bar"
        # Taken away by hand: it is back only if Posture asked again.
        machine.succeed(in_session("poisectl 'layer_effects \"posture-bar\" \"liquid_glass disable\"'"))
        assert not glass()
        machine.succeed(in_session("poise-host ctl switch"))
        until("glass on the bar", lambda: (bool(glass()), "none"), 30)
        until("the bar", shows("posture-bar"))
        assert main_pid() == before, "Posture was started again"
        terminals(2)
        machine.sleep(3)
        shot("after-the-switch")

    with step("nothing crashed on the way"):
        for unit in UNITS:
            assert machine.succeed(alice(f"systemctl --user show {unit} -P NRestarts")).strip() == "0", unit
        machine.succeed("test -z \"$(coredumpctl list --no-legend 2>/dev/null)\"")

    with step("Super+Shift+E asks, and logs out"):
        machine.send_key("meta_l-shift-e")
        until("the question", typing_in("posture"))
        machine.sleep(3)
        shot("log-out")
        # Once more, so that nobody closes their windows by mistake.
        machine.send_key("ret")
        machine.sleep(1)
        shot("log-out-sure")
        machine.send_key("ret")
        machine.wait_until_fails("pgrep -u alice -f poise-host", timeout=120)

    with step("the old session still starts, with Posture"):
        log_in("S[wu]ay")
        # NixOS wraps it.
        machine.wait_until_succeeds("pgrep -u alice -x 'sway|[.]sway-wrapped'", timeout=120)
        shell_runs()
        machine.sleep(10)
        shot("sway")

    assert not went_wrong, "\n".join(went_wrong)
  '';
}
