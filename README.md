# DBAver

DBAver is a Rust/Tauri desktop client for browsing Oracle Database. The desktop
edition offers Oracle only; the shared QoreDB driver source remains in this
fork for upstream compatibility. DBAver is not affiliated with Oracle or DBeaver.

## Connect to Oracle

Open **New connection** and enter a profile name, Oracle host, listener port
(default **1521**), **Service name** (e.g. `FREEPDB1` for Oracle Free), username
and password. This field is a service name, not an SID, a TNS alias, or a JDBC URL.
Click **Test connection**, then **Save & connect**. On a correctly configured TLS
listener, turn on **TCPS (TLS)** under Advanced and enter that listener's port.
TCPS uses the driver's built-in trust roots and hostname verification; custom
CA files, wallets, SSH/proxy, and TNS descriptors are not configured by this app.

Use a database account with **read-only grants** unless you explicitly need
to edit an authorized table. DBAver uses Oracle's [Rust Thin driver](https://oracle.github.io/rust-oracledb/)
and does not require Oracle Instant Client. The pinned driver is a pre-release;
validate it against a disposable development database before relying on it.

## What works in this first version

- Connect, save/reopen profiles in the existing local vault, and browse tables
  and views visible to the Oracle account.
- Inspect columns and primary keys; open a data grid with server-side
  filtering, sorting, and Oracle 12c+ offset pagination.
- Run a single read-only `SELECT` in the SQL editor. Use a qualified name
  such as `SALES.CUSTOMERS` for objects outside your login schema.
- Read common scalar types and small CLOB/BLOB values. Grid insert/delete,
  DDL, PL/SQL, manual transaction controls, and streaming are not enabled.

### Edit one Oracle cell

New connections are read-only. For an authorized account with UPDATE on a
table, edit the saved connection, turn off **Read only**, then open the table's
**Data** tab. Click an editable cell (or focus it and press F2), enter the value,
press Enter, and confirm the update. Escape cancels input; Cancel in the preview
does not send an update. Use NULL or an empty entry for a nullable cell.

Only keyed tables and non-key CHAR, VARCHAR2, NUMBER, and FLOAT columns can
be edited. Views, generated columns, masked data, and bulk/sandbox edits are
not supported. The SQL editor still accepts only read-only SELECT queries.

## Build and test locally

Install stable Rust, Node.js, pnpm, and the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/)
for your platform. From this repository:

```sh
pnpm install --frozen-lockfile
pnpm typecheck
pnpm test:ts
cargo test --manifest-path src-tauri/Cargo.toml -p qore-drivers --no-default-features --features driver-oracle --lib oracle
pnpm tauri dev
```

The ordinary Rust command does not connect to a server. See
[Oracle driver limitations and live-test setup](doc/tests/DRIVER_LIMITATIONS.md#oracle)
for the disposable Oracle Free smoke case.

## Windows x64 installer

Download the `DBAver-Windows-x64` artifact from a successful **DBAver Windows
installer** run on this repository's **Actions** tab. Extract the artifact ZIP,
then use `DBAver_<version>_x64-setup.exe`. The accompanying `.sha256` file can be
compared with `Get-FileHash -Algorithm SHA256 <installer>` in PowerShell.

This NSIS installer installs for the current Windows user. It uses the system
Microsoft Edge WebView2 runtime and downloads Microsoft's bootstrapper if the
runtime is missing, so an initial installation may require Internet access.
The current installer is unsigned and does not use the upstream auto-updater.
The CI smoke test checks installation and uninstallation, not Oracle login.

To build with Windows x64 MSVC, Node.js 24, pnpm, PowerShell 7 and the
[Tauri Windows prerequisites](https://v2.tauri.app/start/prerequisites/#windows):

```powershell
rustup toolchain install 1.99.1 --profile minimal --target x86_64-pc-windows-msvc
pnpm install --frozen-lockfile
$env:RUSTUP_TOOLCHAIN = '1.99.1'
./scripts/build-dbaver-installer.ps1
```

The installer and SHA-256 file are written to `dist/windows/`. The first build
can take a while because DuckDB is compiled into the executable.

## Credits and license

DBAver is a fork of [QoreDB](https://github.com/QoreDB/QoreDB). See the
[contributor guide](CONTRIBUTING.md), [documentation index](doc/README.md),
[Apache 2.0 license](LICENSE), and [BUSL-1.1 license](LICENSE-BSL).
The original module licenses apply unchanged.

The DBAver installer is a Core build and does not issue QoreDB license keys.
Inherited Premium modules retain their upstream license and entitlement
checks. Do not buy a QoreDB key expecting it to activate this installer.
