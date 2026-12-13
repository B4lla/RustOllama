# Provider authentication intent IPC

Separate provider-auth-v1 socket, same UID/private directory, bounded 4096-byte protobuf frames and five-second I/O deadline. Status, propose and withdraw only; messages contain no approval, path, secret, OAuth URL or host evidence. An accepted intent is not authentication or execution. Synchronous socket handler cannot await native process effects. Only trusted application host may execute an intent after independent confirmation. Protocol regression source added, not executed.

## Controller dispatch

Endpoint wraps the actual canonical_onboarding::Login, exposes redacted phases and permitted steps, keeps at most one exact account/attempt/revision intent for 30 seconds, rejects wrong UID/stale revisions/expired intents, and consumes before trusted execution. Independent Confirmation is mandatory for every step; finish/publish still require the real central registry callback/selection review. Socket cannot carry those inputs. Cancel/abort do not claim logout or release. Local launcher must generate a fresh attempt ID and bind the endpoint in the existing leased directory. UI client and concrete human gesture/central authority implementation remain pending. Added queue regression, not executed.

## Native UI client

Shared GPUI/Floem diagnostic-ipc feature, explicit final startup argument --provider-auth-dir <absolute instance directory>. Providers panel suppresses fixture controls in this mode. Request status then propose only the exact allowed step or withdraw the pending step. Each call uses a bounded background read worker, no automatic retry. Cancel local read is not withdraw; refresh status after ambiguity. Phase and pending confirmation are shown in EN/ES; publication is not a live session grant. No credentials, direct approvals, or browser URLs in UI. One client correlation regression added, not run. Host launcher and independent confirmation implementation remain required.

## Interruption and stale UI actions

Native OAuth controller now enters Reconcile before each effectful await (including progress reads), restoring the actual phase only on a successful return. Dropping a future cannot expose the previous actionable phase. UI clears the previous snapshot before sending, suppresses direct synthetic actions in live mode, and offers status refresh rather than replay. Added one UI regression for stale actions and local cancellation, not executed.

## Local launcher and independent human review

HostedLogin binds the separate socket in the directory of the existing F01 lease, generates a random attempt ID, launches the existing prepared/cgroup-gated native login after exact terminal review, and exposes bounded serve/review ticks. Nonblocking /dev/tty via Tokio AsyncFd, fresh random challenge, bounded line, at most 20 seconds and the existing review/intent deadline. No redirected stdin, wire confirmation, automatic yes or arbitrary executable. Each request is confirmed independently, one use, and clock is rechecked after confirmation. The native authority must still provide real independent profile/account/registry verification and registration callbacks; this is a library host entrypoint, not a standalone CLI or an implemented central registry. No external process, authentication, build or tests executed. One exact challenge regression source added.

## Principal-wide native revocation

Added explicit central F18 broker composition for Codex and Claude. Exact latest canonical epoch is mandatory before principal-wide revocation; historical epoch cannot revoke a replacement account. Codex fences canonical admission, then attempts both anchored broker revoke/stop signals and native journal revocation even if one of those two returns an error. Partial publication is reported, not rolled back. Product physical Codex logout requires actual broker inventory revoked and no held dispatch, plus existing canonical/native checks. Claude wrapper revokes canonical then central authority, but does not execute official sign-out or guarantee native process termination. Anchored inventory admission check is only a denial/availability gate, not native entitlement or proof of login. Existing lab-only paths preserved. Regression extended for latest epoch selection; not executed. These product wrappers still need wiring into the top-level service and live UI logout flow; existing onboarding registry callback is not replaced.

## Shared F01 lease with the principal broker

F18's attach_credential_host retains an Arc<Instance>, so requiring a second mutable Instance for OAuth made the two hosts impossible to compose. Native account publication and exact account revocation now use shared Instance references and their existing atomic SQL transactions, and the canonical authentication controller/launcher borrow that same leased instance. Other persistence mutation interfaces are unchanged. The product host must still serialize lifecycle effects and hold the central broker guard. No new database or lease. A regression source covers shared publication/revocation and exclusion of a second instance; not executed.

## Product host drive and live broker admission

Adds a library product launch/drive entrypoint accepting the already attached anchored F18 service and existing native host/registry. Preflight checks exact owner/project and actual broker availability; each requested effect rechecks the broker after independent terminal confirmation. Denial prevents initialization, login, browser, poll, native finish and publication; explicit cancel/abort remain available. Registry selection is freshly acquired only for publication; staging still uses the original linear native receipt. Bounded drive retains the endpoint on pause/error; never retries an effect or enables a suspended broker. Expired intents are discarded before prompting. The central registry implementation and final binary wiring remain separate; no claim that F18 alone proves login or entitlement. One policy regression source added, not executed.

## Native registry recovery boundary

Journal replay now retains exact StageRegistration evidence even after activation. Published lookup requires matching independent anchor; legacy Register entries have no staged receipt. Reserved native-provider-registry-v1 directory is excluded from all synthetic fixture snapshot/bundle paths and destination initialization, including malformed entries. Presence blocks fixture backup before any canonical epoch is published. This is not a production backup or automatic journal repair. One regression source added, not executed.

## Concrete non-secret native registration store

Registry explicitly initializes/reopens a private per-instance directory, retains the F01 lease, stages the actual non-clone Codex receipt by exact account, profile/release/schema/policy/identity/fingerprint/claim/exit evidence, and publishes bounded canonical metadata with no-clobber + file/directory sync and readback. Identical receipt retry is idempotent; changed metadata, unsafe files and preexisting slots fail closed. RegistryHost wraps the native Host to check persisted stage before independent activation; RegisteredAuthority obtains fresh SelectionSource review and matches the exact published journal stage before F01 publication. Ready recovery checks anchored receipt, registry and independent selection without relaunching OAuth. No tokens, credentials, URLs, usernames or raw provider payload are stored. This sidecar is not itself a rollback witness; independent anchor and real native host/entitlement observation remain required. Actual final executable wiring and recovery of RegistrationPending (as opposed to Ready) remain pending. One digest regression source added, not run.

Ready recovery now also checks the live anchored principal broker, refusing a revoked/unavailable account without retrying OAuth. Added a private registry reopen/modified bytes/hardlink/symlink regression and extended the journal activation replay regression. Neither executed.

## Pending registration recovery

Explicit recovery of an anchored RegistrationPending record now reads the exact held claim, stage receipt and anchor, compares all persisted profile/identity fields, requires a fresh independent physical review and rechecks the live broker before activation. No OAuth relaunch, automatic promotion, or recovery of Uncertain/unpublished anchors. F01 publication remains a separate recover_ready step. The physical recovery source still requires a concrete host implementation.

## Resumable recovery composition

The product host can explicitly recover either RegistrationPending or Ready under the same lease and live scope. Activation and F01 publication remain separate durable commits. A new selection review is obtained after activation, with clock and exact account/scope checks; other statuses are refused. Expanded journal regression covers stale anchors, missing accounts and consumed pending receipts. No concrete physical authority is implied.

## Stop-only uncertain recovery

Explicit local recovery fences the exact canonical epoch (or requires no first epoch for unpublished onboarding), revokes the principal broker, and refuses reconciliation while stop signals remain. An independent source must verify exit, effects and registry revocation against the exact published anchor and generation. Only Revoked or LoggedOut can result; never Ready. Supervisor stop delivery and physical review remain external prerequisites. No runtime validation performed.

## Immediate registered supervisor stop delivery

Native account revocation and uncertain recovery now deliver pending stop requests through the actual broker-owned StopRegistry, using the existing one-request-per-grant policy and fail-closed behavior. Delivery is not exit evidence; reconciliation still requires independent terminal review and no durable dispatch hold. No new registry or automatic retry is created.

## Combined PR 32 product stage

The async RegistryReview carries the exact typed `reg-…` EvidenceId returned by the concrete Registry, not a second derived digest. The retained broker and F01 scope gates still run before activation; the concrete RegistryHost checks the exact durable bytes and anchored stage before confirmation. HostedLogin selects against the activated receipt after independent human consent. Legacy digest-only stage records are not silently promoted or migrated. The schema-45 compaction receipt and native registry backup exclusion coexist. No provider, compilation or tests were run.

## Revocation failure and fresh terminal recovery

All three canonical native revocation paths attempt registered supervisor stop delivery even if durable broker revocation fails (anchor verification may enqueue emergency stops). The original revocation error takes precedence; a delivery failure also blocks success. Uncertain Codex recovery rechecks the exact revoked canonical epoch (or absence of any first epoch), broker inventory, both broker revisions and published native anchor after the independent review. Clock regression or expiry at 30 seconds rejects publication, including time spent awaiting the second authority check. This does not constitute a physical review source or proof of process exit. Two regression tests were added for stop delivery error precedence and the recovery time window; not executed.

## Claude service: shared canonical lease and guarded admission

The canonical Claude host can now use the existing F01 Arc<Instance> from credential-host attachment, without reopening the database. Closing a quiescent Claude service drops only its own reference when the broker or another trusted host still holds the lease. The standalone laboratory service remains separate.

The canonical host samples the native monotonic clock after the independent account observation and uses the host wall clock for durable account timestamps. Legacy same-clock wrappers remain available for trusted callers using that domain. Before each canonical IPC tick or terminal action it checks the exact latest native account epoch, proof, revocation status and live project/conversation. The product path also checks the initially pinned credential broker and its anchored inventory; local-only entry points cannot bypass this check. A denial closes admission but preserves the service for drain/recovery. The process-local registry identity cannot replace independent installation/lease authentication at initial composition. Broker dispatch holds are conservatively treated as denial by the existing native broker gate.

Explicit product revocation stops local admission before awaiting durable canonical/broker revocation and registered supervisor stop delivery. Shutdown, drain and recovery remain separate; this is not native sign-out or proof of process death. The service is still a trusted library composition; a concrete authenticated application launcher, native account/entitlement observation, real interactive login/logout and Windows wiring are not supplied by this block. A registry identity regression was written but not executed. No builds, tests, real login or CI were launched manually.

## Product credential startup and Codex admission

The optional Linux daemon feature `linux-product-credentials` exposes `ProductCredentials`, which reopens the existing Secret Service backend through the F01 authenticated local session bus and separate persistent application-backup witness. It retains the originating instance and broker together, rejects implicit provisioning and unconfirmed collection boundaries, and preserves startup recovery. Explicit recovery consumes its owner on error and returns a suspended service on success. Explicit enablement requires operator confirmation and no dispatch hold; suspension attempts registered stop delivery even if durable fencing fails. Privileged management access remains available for cleanup while suspended, but does not grant native launch permission. `ready_parts` supplies the exact pair to the trusted Codex and Claude product library hosts.

The Codex product OAuth host now pins the original broker's process-local registry, rejects use of the laboratory review entrypoint, and rechecks the live account scope and broker after the terminal confirmation and again after independent selection review before publication. Expired or regressed time rejects the effect. The canonical provider session/turn bridge additionally checks the latest exact account epoch. Existing SQL constraints already prevent multiple active epochs; the new regression covers replacement accounts, denied old session/turn bindings, and late historical usage receipts. A separate configuration regression covers unconfirmed or shared witness/vault configuration. Both tests are written, not executed.

This is concrete OS credential-store startup, not proof of provider subscription or a complete native authentication launcher. Initial collection/installation authentication, independent physical provider observation, executable entrypoint, native Claude login/logout, Windows and lockfile/checksum resolution remain pending. No builds, tests, real authentication or manual CI were run.

## Explicit executable startup for Linux product credentials

With the opt-in feature `linux-product-credentials`, the daemon now exposes `product-credentials reopen` and `product-credentials provision`. Both require an existing private F01 directory, an explicit nonzero 64-character lowercase installation identifier, two distinct canonical persistent Secret Service collection paths and a reviewed-boundary flag followed by a fresh challenge on the controlling terminal. The operator must independently verify the backup/sync boundary; the terminal challenge is consent, not proof of the external backup policy. Reopen advances startup journals and is not a read-only status command. Provision is explicit and uses the existing empty-journal/absent-witness gates; no automatic fallback between actions.

The executable prints only a bounded startup status and exits without enabling the broker or attempting provider login. Recovery remains pending for independent review. The retained library owner also exposes bounded paginated canonical account metadata and a conservative summary that distinguishes a recovery-required state from a verified normal service; no credential locators or raw recovery plan are printed. A parser regression covers canonical installation/collection identifiers. No command, authentication, build or test was executed for this change. A persistent native provider launcher, independent physical identity/entitlement source and end-to-end UI selection/login/logout remain separate work.

## Persistent credential inventory daemon (Linux)

`product-credentials serve <dir> <installation-hex> <witness-collection> <vault-collection> --reviewed-boundary` retains the originating exclusive F01 lease and concrete Linux credential owner in the foreground. It uses the same reviewed-boundary terminal challenge and reopens existing authority only. It stays suspended, including when recovery is required. The dedicated `product-credentials-v1.sock` uses private-directory/socket checks, kernel same-UID peer verification, bounded protobuf frames, version/sequence correlation and strictly increasing account/epoch pagination (eight records per page). Only redacted status and canonical account metadata are admitted: no native sign-in, approval, activation, raw credential references or recovery plan on the wire.

`product-credentials status <dir>` and `product-credentials accounts <dir> [<after-id> <after-epoch>]` use this live endpoint without acquiring a competing database lease. Their output is not provider-authenticated login status. A client can continue with the last account/epoch cursor. The foreground owner checks broker maintenance or the exact recovery plan on a one-second cadence; peer reads are bounded by the next maintenance deadline and transport timeout. SIGINT/SIGTERM stop admission, remove the owned endpoint, and perform suspension and registered stop delivery outside cancellable reads. No spawned maintenance task is aborted mid-journal write. Failures are reported rather than automatically restarting or enabling. Offline `product-credentials recover-socket <dir> --confirm` requires the canonical lease, bound owner, and exact stale socket identity/refused connection; it does not reconcile credentials or remove a live endpoint.

The protocol regression checks sequence, keyset ordering and page bounds; not executed. This is a persistent credential inventory service and usable CLI transport, not yet a persistent native provider authentication/dispatch host. Native controllers, independent identity/subscription observation, UI client wiring, login/logout, Windows and lockfile/checksum work remain. No command, build, test, real provider authentication or manual CI was run.

## Live native workbench credential inventory

With Linux `diagnostic-ipc` enabled, GPUI/Floem share the explicit final startup argument `--product-credentials-dir <absolute-instance-directory>`. The existing Providers service-review panel uses the retained daemon's credential inventory socket, not an offline database open. Inventory mode and the separate `--provider-auth-dir` intent mode are mutually exclusive. No connection is attempted at startup; explicit read/poll/cancel controls reuse the existing single-flight worker and discard cancelled or navigation-stale results.

Each validated page presents broker suspension/recovery state, exact account ID/epoch, provider, billing and historical revocation status. Account selection is local inspection only; the next page uses the last exact account/epoch cursor. Refresh resets the cursor and selection; stale controls are invalidated. No provider login, usage, account activation, secret or dispatch permission is inferred or exposed. English and Spanish text identify these limits. Tests for cursor construction and revision-bound selection were written, not executed. The shared UI implementation does not prove that native authentication or either frontend builds or runs. Persistent enabled provider host, independent identity/entitlement, login/logout, operational selection, reconnection, Windows and lockfile/checksum work remain.

### Live review admission hardening

Startup rejects either live provider socket mode together with `--offline-db` before model construction or filesystem I/O. This deliberately keeps the exclusive offline lease separate from the retained daemon, even if a different directory was provided. Both live modes use the same presentation gate: synthetic provider rows, controls and action admission are suppressed. The inventory cursor is available only for suspended/recovery replies with the current protocol version, nonzero sequence and a full page; refresh starts at the beginning and pages are independent live reads, not a transactionally frozen snapshot. Added startup and model regressions and extended cursor regression; none executed. The live inventory still grants no account activation, login or dispatch.

### Credential service shutdown and cursor hardening

Early termination, initial maintenance failure and socket bind failure now share the shutdown fence; the listener is dropped before suspension. Registered stop delivery is attempted even when the shutdown clock fails; the original failure is preserved. Recovery remains independently reviewed. The UI also revalidates page structure before deriving a cursor, including ordering and billing values. Cursor regressions extended, not executed. This does not enable provider dispatch or prove physical process termination.
