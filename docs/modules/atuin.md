# Atuin

- Platforms: Linux and Windows
- Selected by default: No
- Installs Atuin shell history, provides optional shell integration, and
  configures sync login when credentials are available.

Atuin values are `ATUIN_USERNAME`, `ATUIN_PASSWORD`, and `ATUIN_KEY`, with
optional `ATUIN_SYNC_ADDRESS`. Its encrypted bundle is embedded beside the
module definition; the source remains at `secrets/atuin.env.age`. It is decrypted
in memory and plaintext is never written. Atuin login receives the password via
stdin and the encryption key via `ATUIN_ENCRYPTION_KEY`, avoiding interactive
prompts and secret command-line arguments.

With Atuin versions older than 18.24, including Fedora's 18.12.1, setup
runs Atuin's interactive login in the terminal without asking for the age
identity. Enter your Atuin username, password, and sync encryption key when
Atuin prompts. Older versions can echo the sync encryption key, so use a
private, unrecorded terminal. Setup asks you to verify your sync server before
launching login. Configure any custom sync address in Atuin first; the legacy
flow does not use the address from the encrypted bundle. For unattended setup
on these older versions, run `atuin login` in a
terminal first. Once `atuin status` succeeds, setup skips login and continues.
