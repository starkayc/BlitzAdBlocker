# ⚡ Blitz AdBlocker

**Removes the ads from the [Blitz](https://blitz.gg) app.**

![Blitz AdBlocker with blocking turned on](assets/app.png)

## Get started

1. **[Download blitz-adblocker.exe](https://github.com/starkayc/BlitzAdBlocker/releases/latest/download/blitz-adblocker.exe)**
2. Open it and flip the switch
3. Click **Yes** when Windows asks for permission
4. Restart Blitz

Done. You can close the app, the ads stay blocked.

## Quick answers

**Windows says "Windows protected your PC"?**
Click **More info**, then **Run anyway**. It shows up because the app isn't signed.

**How do I undo it?**
Open the app and flip the switch off.

**Ads came back?**
Open the app. If there's a new blocklist, an **Update** button shows up. Click it, then restart Blitz.

**Does it change Blitz?**
No. It only adds a list of ad sites to your Windows hosts file, so they can't load. "Get Premium" banners stay, because those are part of Blitz.

**Another website acts weird?**
The block covers your whole PC. Flip the switch off to check if that's the cause.

<details>
<summary><b>Nerd stuff</b></summary>

**Terminal:** `blitz-adblocker enable`, `disable` or `status`

**Internet:** when it opens, the app downloads the newest blocklist from this GitHub repo. It sends nothing about you.

**Backup:** your old hosts file is saved next to it as `hosts.blitzadblock.bak`

**AdGuard list:**
```
https://raw.githubusercontent.com/starkayc/BlitzAdBlocker/master/blitz-adblock.txt
```

**Build it yourself** (needs [Rust](https://rustup.rs)): `cargo build --release`

</details>
