<img src="assets/icon.svg" width="64" height="64" alt="">

# ClipboardSync

Copy on your iPhone, tap the back of the phone, paste on your Windows PC. It works the other way
too. Text, links and pictures all work.

**[⬇ Download ClipboardSync for Windows](https://github.com/MohsinCoding/clipboardsync/releases/latest/download/ClipboardSync.exe)**

## What you need

- A Windows 10 or 11 PC
- An iPhone with iOS 14 or later
- The phone and PC on the same Wi-Fi, or both signed in to [Tailscale](#use-it-anywhere-optional)

## Set it up (about 2 minutes)

1. **Open the file you downloaded.**
   If Windows says **"Windows protected your PC"**, click **More info → Run anyway**.
   If Windows Firewall asks, click **Allow**.
2. **Scan the first QR code** with your iPhone's Camera and tap **Add Shortcut**.
3. Click **Next** and **pick how you want to trigger it**: double tap or triple tap on the back of
   the phone, or the Action button. Then **scan the second QR code**.
   Your iPhone shows "Connected" and opens the right Settings page.
4. **Do what it says under the QR code:**
   - Double or triple tap: scroll to the bottom and select **ClipboardSync**.
   - Action button: swipe to **Shortcut**, then choose **ClipboardSync**.
5. Click **Next** on the PC and try it. The first time, your iPhone asks for permission:
   tap **Always Allow**.

That's it. ClipboardSync starts with Windows and sits in the system tray, near the clock.
Click its icon any time to open the setup window again.

## How to use it

Copy something, tap the back of your iPhone (or use the trigger you picked), then paste on the
other device. It sends from whichever device you copied on most recently.

## Updates

ClipboardSync updates itself. When a new version comes out, it downloads it in the background and
shows a notification once it's done. To check right now, right-click the tray icon and click
**Check for updates**.

## Use it anywhere (optional)

To sync away from home (for example on mobile data), install the free
[Tailscale](https://tailscale.com/download) app on **both** the PC and the iPhone and sign in to
the same account. Then click the tray icon on the PC and scan the second QR code again.

With Tailscale, your iPhone always uses it, even at home, so it keeps working if your router gives
the PC a new address. To keep it connected, turn on **VPN On Demand** in the Tailscale app's
settings on your iPhone.

## Fixing problems

**"Could not connect to the server"**
- Make sure the phone and PC are on the same Wi-Fi (guest networks usually don't work), or that
  Tailscale is on on both.
- Click the tray icon. If the bottom of the window says **"Firewall may block Wi-Fi"**, click
  **Fix** and approve the prompt.
- Make sure the PC is awake and ClipboardSync's icon is in the tray. If it isn't, open
  `ClipboardSync.exe` again.

**It worked before, but stopped**
Your router may have given the PC a new address. Click the tray icon, go to the second step and
scan the QR code again. (Tailscale stops this from happening.)

**The setup window says "New port: scan this again"**
Scan the second QR code again so your iPhone knows the new connection port.

**Nothing happens when I tap the back of the phone**
Check **Settings → Accessibility → Touch → Back Tap → Double Tap** (or **Triple Tap**) is set to
**ClipboardSync**, and tap firmly near the Apple logo.

**Nothing happens when I press the Action button**
The Action button is on iPhone 15 Pro, iPhone 16 and newer. Press and hold it. Check
**Settings → Action Button** is set to **Shortcut → ClipboardSync**.

**I want a different trigger**
Click the tray icon, go to the second step, pick the new one and scan the QR code again.

**Scanning the second QR code does nothing**
The shortcut must be named exactly **ClipboardSync**. If you see "ClipboardSync 1", delete every
ClipboardSync shortcut and scan both QR codes again.

**Photos from the iPhone don't paste on the PC**
Install the free [HEIF Image Extensions](https://apps.microsoft.com/detail/9PMMSR1CGPWG) from the
Microsoft Store.

## Uninstall

Right-click the tray icon, untick **Start with Windows**, and click **Quit**. Then delete these two
folders (paste each into File Explorer's address bar): `%LOCALAPPDATA%\ClipboardSync` and
`%APPDATA%\ClipboardSync`. Delete the ClipboardSync shortcut on your iPhone too.

## Privacy

Your clipboard goes straight from your phone to your PC, over your own Wi-Fi or your own Tailscale
network. It never passes through anyone else's server. A secret pairing code in the second QR code
stops other people on your Wi-Fi from sending to your PC. The only other thing the app does online
is check this page's releases for updates.
