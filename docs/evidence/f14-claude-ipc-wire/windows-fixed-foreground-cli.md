# Windows fixed foreground CLI workflow (experimental)

The optional ai-daemon feature claude-windows-profile-lab now includes the tracked external launcher and exposes the fixed fence provisioning and normal-user run commands. It does not start a provider from serve, scheduler, model tools or IPC. The feature and all Windows native dependencies remain uncompiled in this development turn.

## One-time setup

Use an existing private, protected, local NTFS directory with an initialized ai-daemon database. If preparing a fresh directory, create it beneath a trusted user-owned local directory, not a shared or reparse path. The directory's owner must be the current user's SID, with a protected DACL granting access only to that SID and SYSTEM. Do not repair or adopt a pre-existing directory automatically. Run ai-daemon init only on the fresh private root. No automatic database migration is performed by these commands.

In a local administrator console of the same Windows account, explicitly provision the stable fence once and create the desired profiles:

    ai-daemon.exe lab-claude-win-fence-init C:\private-data --confirm-maintenance
    ai-daemon.exe lab-claude-win-create C:\private-data first --confirm-maintenance
    ai-daemon.exe lab-claude-win-create C:\private-data second --confirm-maintenance

The maintenance commands require the documented real volume barrier and fail if it cannot be obtained. Do not launch Claude Code elevated.

## Normal-user console

    ai-daemon.exe lab-claude-win-list C:\private-data
    ai-daemon.exe lab-claude-win-verify C:\install\claude.exe
    ai-daemon.exe lab-claude-win-preview C:\private-data first C:\install\claude.exe C:\workspace login --confirm

Use the exact review token printed by that preview:

    ai-daemon.exe lab-claude-win-run C:\private-data first C:\install\claude.exe C:\workspace login REVIEW_TOKEN --confirm-interactive

The local console displays the exact reviewed arguments and requires RUN followed by the token. The native CLI owns all authentication and terminal output. On child exit, the outer Job terminates remaining members, the nested Job is observed empty, and a separate RELEASE confirmation is required before the same stable file returns to Idle. The launcher rejects elevated tokens. Repeat preview/run for status, logout, open or resume and the explicitly selected second profile. The native /usage command remains the manual way to view subscription limits. No automatic account rotation or billing fallback.

The normal run needs the preprovisioned stable fence, a real signed native binary with available cached revocation evidence and the OS system directory. Optional Git Bash override is not yet accepted. Shared Windows credential-store separation is not proven by directories; verify the reported provider account and subscription inside Claude Code. The run command prints direct child exit status, not provider authorization. If a launch, wait, release or persistent transition fails, do not delete the fence: inspect it with lab-claude-win-fence-review. Independent crash recovery and embedded ConPTY are still unavailable. This is a conservative external human console path, not a production or validated native managed launch. The CLI checks supplied path ancestry before canonicalization; no new dependencies.
