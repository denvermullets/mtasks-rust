# Setting up the JAIT Android app

You'll need the JAIT desktop app running on your Mac, and the APK installed on your phone (ask a developer).

## 1. Sign in

1. On the Mac: JAIT **Settings › Pair a phone › Sign in a phone…**
2. On the phone: open JAIT, tap **Scan QR from the desktop app**, and scan the code.

The code lasts 5 minutes. If it expires, click **New code**.

## 2. Set up Tailscale

1. In the [Tailscale admin console](https://login.tailscale.com/admin/dns), under **DNS**, turn on **MagicDNS** and **HTTPS Certificates**.
2. On the Mac: install the Tailscale app, sign in, and restart JAIT.
3. On the phone: install Tailscale from the Play Store, sign in with **the same account**, and turn it on.

## 3. Pair with your Mac

1. On the phone: **Terminals › Pair a Mac**, then **Scan the QR**.
2. On the Mac: JAIT **Settings › Pair a phone › Pair a phone…**
3. Scan the code with the phone, then click **Approve** on the Mac.

**If the phone says "Can't reach":** check that both devices are on the same Tailscale account, Tailscale is on, and JAIT is running on the Mac.
