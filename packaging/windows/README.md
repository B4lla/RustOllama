# Optional Windows scheduler notification identity package

This is **laboratory packaging source**, not the product installer. It provides the exact Start-menu AppUserModelID expected by the existing WinRT adapter. WiX v4-format MSI, per current user, no elevation, no service, no auto-start, no custom action. The shortcut launches only `--help`. Uninstall removes its installed binary/shortcut/registry marker, not scheduler roots or user results.

Build and inspect on Windows with an independently installed and approved WiX toolset supporting the v4 schema. No automatic download, installation or publishing in the repository. From repository root (PowerShell):

```powershell
cargo build -p ai-agent-core --features scheduler-lab-operator --bin scheduler-probe --release
$probe = (Resolve-Path .\target\release\scheduler-probe.exe).Path
Get-FileHash $probe -Algorithm SHA256
wix build -arch x64 -d "ProbeExe=$probe" .\packaging\windows\scheduler-notice-lab.wxs -o .\target\scheduler-notice-lab.msi
Get-FileHash .\target\scheduler-notice-lab.msi -Algorithm SHA256
```

Review the MSI's scope, files, shortcut and MsiShortcutProperty table before installation. Only if the operator chooses to install locally:

```powershell
msiexec.exe /i .\target\scheduler-notice-lab.msi
Get-StartApps | Where-Object { $_.AppID -ceq 'RustOllama.Scheduler.Lab' }
```

Require exactly one identity, current interactive session, private lab roots with reviewed ACLs, trusted binary hash and explicit notification opt-in. MSI signing, product packaging, upgrades, Windows ACL checks and physical toast validation remain gates. No build/install performed.

References: https://learn.microsoft.com/en-us/windows/win32/shell/enable-desktop-toast-with-appusermodelid ; https://docs.firegiant.com/wix/schema/wxs/shortcutproperty/ ; https://docs.firegiant.com/wix/schema/wxs/packagescopetype/ .
