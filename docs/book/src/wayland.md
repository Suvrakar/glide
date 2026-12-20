# Wayland

On Linux, Glide supports X11 directly and Wayland through the xdg-desktop-portal. The portal path is implemented but **not yet verified on real hardware**; GNOME is the first target.

Set `GLIDE_BACKEND=x11` to force the X11 path, or `GLIDE_BACKEND=portal` to force the portal.

## What you are approving

On Wayland, Glide goes through your desktop's portal dialogs:

- `glide shot` and `glide --dry-run do` ask for **screen capture only** (a plain screen-share dialog). This is never remembered and never grants mouse or keyboard control.
- Real input (`glide click`, `glide type`, `glide do`, `glide mcp`, ...) asks for **screen capture + remote control**. By default the approval is remembered: the portal returns a restore token, which Glide saves (owner-only, mode 0600) to `~/.local/share/glide/portal-restore-token` (`$XDG_DATA_HOME/glide/portal-restore-token` if that is set). Later runs present it and skip the dialog.

## The token is a credential

Any program running as your user that can read the token can ask the portal for remote control of your desktop without a dialog (from the same app context). Your desktop still shows its screen-sharing indicator while a session is live.

- **Revoke:** delete `~/.local/share/glide/portal-restore-token` (and log out to end any session still running). Glide then asks again next time. The desktop may keep its own record of the grant, which deleting the file does not clear, so if the token may have been copied, treat it as still usable.
- **Opt out:** set `remember_portal_permission = false` under `[safety]` in the config file. Glide then asks every time, never saves a token, and deletes an existing one.

## Known limitations

- Text is typed as keysyms, so characters that are not in your active keyboard layout may be dropped on Wayland (verification pending).
