# First private Windows store setup

The existing Windows foreground path needed a prepared owner/SYSTEM-protected directory and initialized product database but provided no safe initial entry. New explicit command, in a normal (not elevated) console:

```powershell
ai-daemon lab-claude-win-init "$env:LOCALAPPDATA" RustOllama-Claude --confirm-new-store
```

The parent is an existing canonical local NTFS directory with actual user ownership and an allow-only DACL limited to user, SYSTEM and Administrators. No network/reparse paths, public or foreign trustees, existing target, arbitrary nested name or reserved DOS name. Some enterprise or customized AppData ACLs will be refused; choose an explicitly trusted existing user-owned parent with compatible ACLs, never relax the store's ACL to make the command succeed. The parent handle is retained across exclusive creation and final checks. The user must type CREATE STORE RustOllama-Claude in the local console. No contents are written to the empty new directory until its owner and protected user/SYSTEM DACL are verified. No modification of the parent or existing files. The existing journal lock is initialized and the product Instance::initialize API creates its normal SQLite database; no second registry and no automatic schema migration. The final store is checked again after database close. Failure leaves partial new state for inspection; no implicit retry, deletion or adoption.

Then close the product daemon if necessary, use an elevated console of the SAME Windows account for the existing fence-init and create commands, and return to normal-user console for preview/run. Admin volume flush remains required to durably provision the fence. This command does not log in, run Claude, create an entitlement, or activate a managed dispatcher. Existing initialized roots use the previous maintenance flow unchanged; this is a fresh-store entry, not migration. Regressions written, not run; real Windows ACL behavior, SQLite creation and administrative flush still require validation. No new dependencies.
