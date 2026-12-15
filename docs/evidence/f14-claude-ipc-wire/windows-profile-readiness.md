# Consistent Windows profile readiness

The same private AppData, Roaming and Local directory checks now apply to listing, importing an existing profile, reading its diagnostic, previewing and revalidating an external session. Availability no longer ignores a missing AppData parent or overlap with the account's config/temp directories. This is a stricter registration policy: existing incomplete profiles remain removable but unavailable until explicitly repaired by the operator. New profile creation already provisions all six directories.

The Windows CLI list includes fixed_fence_ready, matching the desktop inventory. The desktop entry also exposes the existing bounded redacted auth diagnostic for an explicitly supplied official report, never a provider authentication grant or quota source. No new account database, scraping, credentials, or platform dependency. Tests/build not run.
