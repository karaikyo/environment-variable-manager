# Environment Manager

Portable Windows 11 x64 environment-variable manager built with Rust, native
Windows controls and bundled SQLite.

Extract the package into a writable local folder and run
`environment-variable-manager.exe` as an ordinary user. Sign-in startup is enabled
by default after healthy initialization; the main window lets you disable it.
Closing the window keeps monitoring in the tray. Use **Exit** to stop it.
[Run and update instructions](RUN-UPDATE.md) explain data preservation and backups.
Use **Check for updates** to look up published releases on GitHub, including
previews. If a newer version is available, **Open release page** takes you to
the download in your browser. Install the ZIP manually and keep `data/`.

Browse and search user and system variables separately. Each value entry has its
own row. Click a row to see its expanded value below the list. For example,
%SystemRoot%\System32 displays the Windows installation path with \System32
appended. The preview is read-only and copyable.

The preview keeps `%PATH%` references as written in either scope, even when
PATH has a single entry. For example, `%Path%\bin` stays `%Path%\bin`. References
to other saved variables with multiple entries also stay as written, including
when reached through a nested reference. A trailing separator counts as an
empty entry. Eligible references such as `%SystemRoot%` still expand in
individual PATH rows.

Double-click a row or press **F2** on the selected row to edit its raw text.
**Enter** finishes the edit in the draft and **Esc** cancels the current row edit.
Use **Save** to apply the selected draft or **Discard** to reload the saved value.
You can create and delete variables. Editing preserves their plain or expandable
registry type. Navigation and the tray preserve unsaved drafts. System writes request
same-account administrator consent through a short-lived helper.

History records app-made edits and observed persistent external changes. It is an
observed history, not a complete audit. The separate history window shows exact
before/after entries, marks additions/edits/deletions with color and text, and
supports selected/all-variable browsing and clearing completed history. Settings,
baselines, history and pending recovery live unencrypted in `data/` beside the
executable. Storage failure blocks app writes and preserves data for recovery.

The implementation includes tray/startup/exit, monitoring recovery after resume,
and verified-backup database migration. Actual sleep/hibernate, sign-in/Explorer,
UAC system writes, Windows environment UI edits, visual/keyboard/accessibility,
cold-start timing and physical-disk-full checks still require the
controlled acceptance session. Automated
fixtures do not turn these unperformed checks into a release pass.

## Offline development

Use the installed Rust/MSVC/Windows SDK toolchain and Cargo cache. Build scripts do
not download or install software. Local tool paths are explicit in
`scripts/cargo.ps1`, which configures only its child process.

```powershell
./scripts/build.ps1                  # release product
./scripts/test.ps1                   # behavioral and owned native fixtures
./scripts/build.ps1 -Fixtures        # developer diagnostics, never packaged
./scripts/test-package.ps1           # build and verify clean archive contents
./scripts/package.ps1                # versioned x64 candidate in dist/
```

Packaging uses an explicit file whitelist and refuses to overwrite an existing
archive. Choose a new `-OutputDirectory` for another build. Keep `data/` when
updating, and never share it as part of an application package. All test fixtures
use disposable data and owned registry keys/variables. Product execution copies
may use ordinary-user Temp folders to avoid this workspace's low-integrity label;
no security policy is changed. Required [third-party notices](THIRD-PARTY-NOTICES.md)
are included in the archive. Environment management and variable history work
offline. The app contacts GitHub only when you request an update check.

See [automated releases](RELEASING.md) for tag-triggered Windows builds, preview releases and manual build verification.

See [CHANGELOG.md](CHANGELOG.md) for changes in each version.
