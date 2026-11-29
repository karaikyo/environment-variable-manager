<p align="center">
  <img src="res/icon.png" alt="Environment Manager icon" width="88" height="88">
</p>
<h1 align="center">Environment Manager</h1>
<p align="center">Edit Windows environment variables, preview expanded paths, and see what changed.</p>

<p align="center">
  <a href="https://github.com/karaikyo/environment-variable-manager/releases">Download for Windows</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#build-from-source">Build from source</a> ·
  <a href="CHANGELOG.md">Changelog</a>
</p>

Environment Manager is a portable desktop app for **Windows 11 x64**, built with
Rust, native Windows controls, and bundled SQLite.

## Features

- **Find variables quickly.** Browse user and system variables separately and
  search by name or value.
- **Edit one entry at a time.** View `PATH` and other lists one entry per row.
  Select a row to preview eligible references such as `%SystemRoot%`.
- **Control when changes take effect.** Create, edit, and delete variables with
  explicit **Save** and **Discard** controls. Windows prompts for administrator
  consent when you save system changes.
- **See what changed.** Browse before-and-after values for app-made edits and
  external changes the app observed. The app continues monitoring in the system tray after you close the main window.

## Quick start

1. Download the Windows x64 ZIP from [GitHub Releases](https://github.com/karaikyo/environment-variable-manager/releases).
2. Extract the ZIP into a writable local folder and run
   `environment-variable-manager.exe` as your regular Windows user.
3. Select a variable, then double-click a value entry or press **F2** to edit
   it. Press **Enter** to finish the row edit, then click **Save** to apply it.

Launch at sign-in is enabled after successful first initialization. You can
change it in the main window. Use **Exit** to stop the app.

## Updates and local data

Use **Check for updates** in the main window to find a newer release. Exit the app
before replacing its files and keep the full `data/` directory. It contains
settings and variable history in an unencrypted SQLite database. See the
[run and update guide](RUN-UPDATE.md) for backup and migration details.

## Build from source

On Windows, use PowerShell with the Rust MSVC toolchain, MSVC build tools,
the Windows SDK, and Cargo dependencies already available in the local cache.

```powershell
./scripts/build.ps1
./scripts/test.ps1
```

## Project documentation

- [Changelog](CHANGELOG.md)
- [Project notes](PROJECT-NOTES.md)
- [Release process](RELEASING.md)
- [Third-party notices](THIRD-PARTY-NOTICES.md)
