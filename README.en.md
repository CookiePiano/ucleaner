<h1 align="center">
  <img src="assets/linux/io.github.cookiepiano.UCleaner.svg" width="128" alt="UCleaner icon"><br>
  UCleaner
</h1>

<h3 align="center">A simple one-click cleaner for Ubuntu</h3>

<p align="center">
  It shows how much space you can free up as soon as it opens, and one click does the rest.<br>
  Your photos, documents and passwords stay safe. The trash is only emptied if you switch it on.
</p>

<p align="center">
  <a href="#features">Features</a> ·
  <a href="#install">Install</a> ·
  <a href="#license">License</a> ·
  <a href="README.md">한국어</a>
</p>

![First screen, light on the left and dark on the right](docs/images/main-en.webp)

<p align="center">
  <img src="docs/images/clean-en.webp" width="49%" alt="Cleaning up with one click">
  <img src="docs/images/choose-en.webp" width="49%" alt="Choosing what to clean">
</p>

## Features

- **One click**: clears temporary files of browsers and apps, old system logs and error reports.
- **Your choice**: shows the size of every item and lets you switch it on or off. For system logs you choose to keep the last 1, 7 or 30 days.
- **You stay signed in**: browsers and apps only lose temporary files, so sign-ins and settings stay. While they are open they are left alone.
- **No accidents**: the trash and older app versions are off at first. If you switch them on, the app warns you that this can't be undone.
- **One password**: asks once, for system files only. If you cancel, it still cleans everything that needs no password.
- **Quiet**: only cleans when you press the button. It never connects to the internet and collects no data.

Available in Korean and English, with a light and a dark look. Screen readers are not supported yet.

## Install

Needs an Intel/AMD 64-bit (x86_64) PC with Ubuntu 26.04. Download the `.deb` file from [Releases](../../releases).

- **Install**: run `sudo apt install ./ucleaner_*_amd64.deb` in the download folder, then open UCleaner from the app menu.
- **Update**: the app does not tell you about new versions. Delete the old `.deb` file, download the new one and run the same command. Your settings stay.
- **Remove**: run `sudo apt remove ucleaner`.

If something goes wrong, please tell us in [Issues](../../issues). For security problems there is [a private way](SECURITY.md).

<details>
<summary>What it cleans</summary>

| Item | What it is | Default | Password |
|---|---|---|---|
| Browser temporary files | Cache of Firefox, Chrome, Chromium, Edge and Brave | On | |
| App temporary files | Cache of Discord, Slack, Thunderbird and VS Code. Only shown if there is any | On | |
| Old system logs | Logs older than 1, 7 or 30 days | On | Yes |
| Recently opened files | Clears the list only, your files stay | Off | |
| Trash | Can't be undone | Off | |
| Older app versions | Snap versions that a newer one has replaced | Off | Yes |
| Photo previews | Small pictures made by the file manager | Always | |
| Error reports | Left behind when an app stopped working | Always | Sometimes |
| Installers kept by the system | Package files that APT has downloaded. Your Downloads folder is left alone | Always | Yes |

The app shows the three "Always" items in one row, "Other temporary files".

</details>

<details>
<summary>Keys</summary>

| Key | Action |
|---|---|
| `Enter` | Clean up |
| `Esc` | Back |
| `Ctrl+Q` `Ctrl+W` | Close |

Choosing items needs a mouse.

</details>

<details>
<summary>Build it yourself</summary>

Needs Rust 1.95 or newer.

```sh
cargo xtask package   # writes the .deb file to dist/
cargo nextest run     # tests that only use temporary folders
```

System files are cleaned by the installed `/usr/libexec/ucleaner/ucleaner-helper`. Without installing the package, the app can't clean items that need a password.

</details>

## License

Free to use, change and share, under either [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.

The licenses of the bundled font, icons and libraries are in `THIRD-PARTY-NOTICES.txt` inside the package. This app is not affiliated with Canonical. Ubuntu is a trademark of Canonical Ltd.
