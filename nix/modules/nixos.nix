# Posture on NixOS: `programs.posture.enable = true;` next to
# `programs.sway.enable` or Poise's module. docs/INSTALL.md is the guide.
#
# It needs no Home Manager: the user units come with the package, and they
# start only in a session that speaks sway's IPC.
self:
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.programs.posture;
  json = pkgs.formats.json { };
  keys = "${cfg.package}/share/posture/sway/posture.conf";
in
{
  options.programs.posture = {
    enable = lib.mkEnableOption "Posture, a desktop shell for Poise and sway";

    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.posture;
      defaultText = lib.literalExpression "posture.packages.\${system}.posture";
      description = "The Posture package.";
    };

    settings = lib.mkOption {
      inherit (json) type;
      default = { };
      example = {
        idle.lock_after_s = 600;
        bar.clock_date = true;
      };
      description = ''
        The defaults for every user of this computer. What a user changes in
        Posture's own settings goes to `~/.config/posture/settings.json` and
        wins. The names are those of `crates/model/data/settings-defaults.json`.
      '';
    };
  };

  config = lib.mkIf cfg.enable {
    environment.systemPackages = [ cfg.package ];

    environment.etc."posture/settings.json" = lib.mkIf (cfg.settings != { }) {
      source = json.generate "posture-settings.json" cfg.settings;
    };

    # The keys. Sway's own default config includes this folder, and Poise's
    # built-in one its own; a config of the user's takes one line more.
    environment.etc."sway/config.d/posture.conf".source = keys;
    environment.etc."poise/config.d/posture.conf".source = keys;
    # Posture brings the bar. This hides the one in sway's default config.
    environment.etc."sway/config.d/posture-bar.conf".text = ''
      exec_always swaymsg -q bar bar-0 mode invisible
    '';

    # The bar's icons are characters of a Nerd Font.
    fonts.packages = [
      pkgs.nerd-fonts.ubuntu-sans
      pkgs.ubuntu-sans
      pkgs.jetbrains-mono
    ];

    # The lock screen's password. It asks the fingerprint reader itself, and
    # PAM would hold the reader while it waits for a finger.
    security.pam.services.posture-lock.fprintAuth = lib.mkDefault false;

    # The password dialog. NixOS starts polkit's helper from a socket.
    security.polkit.enable = true;

    # What the panel's pages talk to.
    programs.dconf.enable = lib.mkDefault true;
    services.pipewire = {
      enable = lib.mkDefault true;
      pulse.enable = lib.mkDefault true;
    };
    services.upower.enable = lib.mkDefault true;

    # Which screen or window an app may see (docs/SHARING.md). Before the
    # default of a compositor's module, after a line of the user's own.
    xdg.portal.wlr.settings.screencast = {
      chooser_type = lib.mkOverride 900 "dmenu";
      chooser_cmd = lib.mkOverride 900 "${lib.getExe' cfg.package "posture"} share";
    };

    systemd.packages = [ cfg.package ];
    systemd.user.services =
      lib.genAttrs
        [
          "posture"
          "posture-idle"
          "posture-polkit-agent"
        ]
        (_: {
          # NixOS does not read a unit's [Install] section.
          wantedBy = [ "graphical-session.target" ];
          # The session's PATH, not the short one NixOS gives a service.
          enableDefaultPath = false;
        });
  };
}
