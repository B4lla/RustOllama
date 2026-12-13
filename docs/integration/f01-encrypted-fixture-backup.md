# Canonical encrypted fixture backup and content diagnostics

Source #1 74bd382474c37303518c1d31ddd7de8143c68023. Adds bounded CAS candidate preflight (physical verification, deduplication, explicit exclusions, no export authority) and restore content comparison (missing suppressions, resurrected records, changes and scope retirement). Adds authenticated lab envelope, versioned backup key selectors, rotation contract, and Windows-only CurrentUser DPAPI protected key journal. No raw key in command-line arguments. Uses explicit ring and zeroize dependencies.

This is not a production backup service. Real application history, credentials, rollback witness and live authority must not be copied through the synthetic fixture workflow. No automatic restore, no key migration, no background rotation. File-level fixture export/review/restore is integrated separately. Nine diagnostic regressions imported; no builds, tests, real migrations or manual CI executed.
