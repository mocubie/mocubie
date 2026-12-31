# Recovering packages

## Find and repair a damaged installation

Open **Manage packages**. The shield checks the distributed files against the installed inventory, even if the package manifest cannot be opened. The circular arrow opens **Repair from original ZIP**. Use a ZIP you trust. Check the version and dependency groups before confirming. Close open windows for this package and let its tasks finish first.

The CLI lists healthy applications even when another package fails to load. A warning on stderr identifies each skipped package. The JSON list on stdout keeps its normal array format. Inventory checks for migration remain strict.

```powershell
$id = "org.example.words"
$zip = "D:\Downloads\org.example.words-0.1.0.zip"
mocubie list --json
mocubie verify $id --json
$plan = mocubie repair $id $zip --preview --json | ConvertFrom-Json
$plan
```

After reviewing the plan, use its token to confirm.

```powershell
mocubie repair $id $zip --confirm $plan.token --json
mocubie verify $id --json
```

Repair requires a readable installation record and the original ZIP. Mocubie stores only the ZIP's SHA-256 checksum and discards its path and filename. You can select a moved or renamed copy. The package ID, version and ZIP SHA-256 must match the registration. Repacking the same source can produce different bytes. The checksum only establishes a match to the installation record. It cannot authenticate a publisher.

If the original ZIP is missing or the package is incompatible with this host, use the trash icon beside the package ID in **Manage packages**. **Standard uninstall** (`mocubie uninstall PACKAGE`) retains the package's data for a later installation. Removing the data of an unavailable package also requires a matching installation inventory. If the registration is damaged, avoid replacing it or deleting directories by hand.

Preview validates the ZIP without running its scripts. Confirmation checks the token again under an exclusive package lease. A changed ZIP, installation or dependency selection requires another review. The host prepares and verifies a new slot before atomically switching the registration. A failed preparation leaves the previous registration intact. **Install** still refuses a second copy of the same package. **Upgrade** still requires a newer version.

Settings, presets, app data and run history remain associated with the package ID. When the old runtime record is missing or unreadable as JSON, the plan reports `restoresGroupSelection: false`. Review the required groups and re-enable any optional groups afterwards. The previous slot, if present, stays in package storage. Its identifier is `previousSlot` in the preview. It may contain modified or additional files. The cleanup below leaves this copy alone.

## Recover from an interrupted removal

After a standard uninstall or a discarded import, reopen the library. If the package is still listed, retry the removal. If it is gone, you can reinstall it. Close applications holding the old files and review interrupted work to reclaim any remaining installation files. Keep unrecognized directories for inspection.

When you choose to remove package data, Mocubie checks for registered development folders and known outputs before moving anything. Move the reported items to a safe location first. Back up other files you need as well. For files and directories reported as outputs inside the package’s data folder, Mocubie keeps relative path fingerprints in package state even when history is off. Clearing history removes the run records and leaves this protection in place.

An interrupted data removal is rolled back when the library reopens unless the new registration and metadata were already committed. After that point, Mocubie retries removal of the quarantined files. Close programs holding files open and retry if cleanup is still pending.

## Review interrupted work

Use the brush in the **Manage packages** title bar. The review shows the number of eligible folders, their combined logical size and the number of unverified transactions kept. Confirm only after reviewing those figures. Hard links can reduce the space actually released.

```powershell
$plan = mocubie cleanup --preview --json | ConvertFrom-Json
$plan.items
$plan.skipped
```

To remove the reviewed items, supply the token from that preview.

```powershell
mocubie cleanup --confirm $plan.token --json
```

The host records work in `packages/.transactions` before unpacking, preparing a managed environment or retiring an installation or environment. It normally removes the receipt on completion. Interrupted work and failed retirements can leave receipts for later review.

Run temporary directories have separate leases. On startup, history reads and new runs, Mocubie checks for abandoned directories and removes those whose identity it can verify. This works with history disabled. Live runs keep their temporary files.

Cleanup requires exclusive storage access. It checks each receipt against the owning library, directory identity, expected layout, package lease, active registration and runtime binding. It protects paths referenced by saved settings, presets, parameter memory, registered development folders and recorded output files. Links, reparse points, unrecognized layouts and unverifiable items are skipped. Directories without receipts are never discovered by name alone.

Confirmation rechecks the candidate list and a fingerprint of file names, types, sizes and modification times. If the review changes, preview again. Removal is limited to the inspected entries. An external lock can interrupt removal after some items have been deleted. Close programs holding those files and review the remaining work again. This cleanup does not purge application data, development sources, dependency caches or migration copies.
