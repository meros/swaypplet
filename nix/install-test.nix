# Posture on a computer that has never seen it: a NixOS VM with plain sway,
# a user without any config, and the module with its one line
# (docs/INSTALL.md). The shell starts, the screen locks and opens with the
# password, and an administrator's question gets one password dialog.
#
#   nix build -L .#install-test     (screenshots in ./result)
{ pkgs, module }:
pkgs.testers.runNixOSTest {
  name = "posture-install";

  nodes.machine = {
    imports = [ module ];

    # What the guide says.
    programs.sway.enable = true;
    programs.posture.enable = true;

    # A default for everybody on this computer, that Settings can still change.
    programs.posture.settings.idle.lock_after_s = 1234;

    # The computer: a user, and a login without typing.
    users.users.alice = {
      isNormalUser = true;
      extraGroups = [ "wheel" ];
      password = "correct horse";
    };
    services.greetd = {
      enable = true;
      settings = {
        initial_session = {
          command = "sway";
          user = "alice";
        };
        # A login screen that is a sway of its own, with the same system config.
        default_session.command = "sway";
      };
    };

    # Something only an administrator may start.
    systemd.services.errand = {
      serviceConfig.Type = "oneshot";
      script = "touch /run/errand-done";
    };

    # A VM without 3D.
    virtualisation = {
      memorySize = 3072;
      cores = 2;
      qemu.options = [ "-vga none -device virtio-gpu-pci" ];
    };
    hardware.graphics.enable = true;
    environment.sessionVariables = {
      WLR_RENDERER = "pixman";
      GSK_RENDERER = "cairo";
    };
  };

  testScript = ''
    import shlex


    def alice(command):
        """A command as alice, with her session's bus."""
        env = "XDG_RUNTIME_DIR=/run/user/1000 DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus"
        return f"su alice -c {shlex.quote(env + ' ' + command)}"


    def in_sway(command):
        machine.succeed(alice(f"SWAYSOCK=$(ls /run/user/1000/sway-ipc.*.sock) swaymsg {command}"))


    def wait_for_log(unit, text, count=1):
        """Wait until `unit` has said `text` `count` times."""
        machine.wait_until_succeeds(
            f"test $(journalctl -b --no-pager -t {unit} | grep -c -- {shlex.quote(text)}) -ge {count}",
            timeout=120,
        )


    UNITS = ["posture", "posture-idle", "posture-polkit-agent"]

    machine.wait_for_unit("multi-user.target")

    with subtest("the shell starts with the session"):
        for unit in UNITS:
            machine.wait_until_succeeds(alice(f"systemctl --user is-active {unit}"), timeout=180)
        # The bar is a surface on the screen, not only a process.
        machine.wait_until_succeeds(
            alice("busctl --user status org.freedesktop.Notifications"), timeout=60
        )
        wait_for_log("posture-polkit-agent", "polkit agent registered for session")
        machine.sleep(5)
        machine.screenshot("desktop")

    with subtest("the icons have a font"):
        assert "Nerd" in machine.succeed("fc-list ':charset=f0425' family")

    with subtest("it finds the programs it runs"):
        machine.succeed(alice("posture lock --check"))
        path = machine.succeed(
            "tr '\\0' '\\n' < /proc/$(systemctl --user -M alice@ show posture -P MainPID)/environ | grep ^PATH="
        ).strip().removeprefix("PATH=")
        for program in ["swaymsg", "brightnessctl", "wf-recorder", "xdg-open", "systemctl"]:
            machine.succeed(f"PATH={path} command -v {program}")

    with subtest("the computer's defaults hold until the user changes one"):
        read = alice("posture settings get idle.lock_after_s")
        assert machine.succeed(read).strip() == "1234"
        machine.succeed(alice("posture settings set idle.lock_after_s 900"))
        assert machine.succeed(read).strip() == "900"

    with subtest("it locks, refuses a wrong password and opens with the right one"):
        machine.succeed(alice("loginctl lock-session $(loginctl show-user alice -P Display)"))
        wait_for_log("posture-idle", "session locked")
        machine.sleep(3)
        machine.screenshot("locked")
        machine.send_chars("wrong\n")
        wait_for_log("posture-idle", "password attempt 1 failed")
        machine.sleep(1)
        machine.send_chars("correct horse\n")
        wait_for_log("posture-idle", "lock: clean unlock")

    with subtest("the keys work without a line of config"):
        def sway_says(what, jq):
            get = alice(f"SWAYSOCK=$(ls /run/user/1000/sway-ipc.*.sock) swaymsg -r -t {what}")
            machine.wait_until_succeeds(f"{get} | ${pkgs.jq}/bin/jq -e '{jq}'", timeout=30)

        # A program from the launcher.
        machine.send_key("meta_l-spc")
        machine.sleep(3)
        machine.send_chars("foot")
        machine.sleep(3)
        machine.screenshot("launcher")
        machine.send_key("ret")
        sway_says("get_tree", '[.. | .app_id? // empty] | index("foot") != null')
        # The key sheet, which the same key puts away.
        machine.send_key("meta_l-f1")
        machine.sleep(4)
        machine.screenshot("keys")
        machine.send_key("meta_l-f1")
        machine.sleep(2)
        # Back to the workspace with the window.
        in_sway("workspace 2")
        sway_says("get_workspaces", "any(.[]; .focused and .num == 2)")
        machine.sleep(2)
        machine.send_key("meta_l-tab")
        sway_says("get_workspaces", "any(.[]; .focused and .num == 1)")
        machine.sleep(2)
        # The whole screen.
        machine.send_key("print")
        machine.sleep(4)
        machine.send_key("ret")
        machine.wait_until_succeeds(
            "ls /home/alice/Pictures/Screenshots/screenshot-*.png", timeout=30
        )
        machine.send_key("meta_l-ctrl-l")
        wait_for_log("posture-idle", "session locked", 2)
        machine.sleep(2)
        machine.send_chars("correct horse\n")
        wait_for_log("posture-idle", "lock: clean unlock", 2)

    with subtest("a locked screen goes dark, and a key lights it"):
        powered = alice("SWAYSOCK=$(ls /run/user/1000/sway-ipc.*.sock) swaymsg -r -t get_outputs")
        machine.succeed(alice("posture settings set idle.blank_after_s 5"))
        machine.succeed(alice("loginctl lock-session $(loginctl show-user alice -P Display)"))
        wait_for_log("posture-idle", "session locked", 3)
        machine.wait_until_succeeds(f"{powered} | grep '\"power\": false'", timeout=60)
        machine.send_key("shift")
        machine.wait_until_succeeds(f"{powered} | grep '\"power\": true'", timeout=20)
        machine.send_chars("correct horse\n")
        wait_for_log("posture-idle", "lock: clean unlock", 3)

    with subtest("a question for an administrator is one password dialog"):
        in_sway("exec systemctl start errand")
        wait_for_log("posture-polkit-agent", "polkit: starting helper")
        machine.sleep(3)
        machine.screenshot("dialog")
        machine.send_chars("correct horse\n")
        machine.wait_for_file("/run/errand-done", timeout=60)
        machine.succeed(
            "test $(journalctl -b --no-pager -t posture-polkit-agent | grep -c 'polkit: starting helper') = 1"
        )

    with subtest("nothing crashed on the way"):
        machine.fail(alice("systemctl --user is-failed posture posture-idle posture-polkit-agent"))
        for unit in UNITS:
            assert machine.succeed(alice(f"systemctl --user show {unit} -P NRestarts")).strip() == "0", unit

    with subtest("a login screen that runs under sway gets none of it"):
        machine.execute(alice("SWAYSOCK=$(ls /run/user/1000/sway-ipc.*.sock) swaymsg exit"))
        greeter = "systemctl --user -M greeter@"
        machine.wait_until_succeeds(f"{greeter} is-active graphical-session.target", timeout=120)
        machine.succeed(f"{greeter} show-environment | grep SWAYSOCK=")
        for unit in UNITS:
            state = machine.succeed(f"{greeter} show {unit} -P ActiveState -P ConditionResult").split()
            assert state == ["inactive", "no"], f"{unit}: {state}"
  '';
}