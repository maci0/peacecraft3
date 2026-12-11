# Unreleased

Next release: [0.25.0](0.25.0.md) (draft; heading loses “(unreleased)”
when the `v0.25.0` tag is cut). Changes since the last tagged release
(`v0.24.0`) that will ship in it are listed there under Breaking
changes / Added / Fixed. Add new pending changes to `0.25.0.md`, not
here, so the draft notes and `Cargo.toml` version never drift apart.
On tagging: bump `[workspace.package].version`, regenerate
`Cargo.lock` (`cargo update -w`), update `README.md` “Status” and
`SECURITY.md` supported version, and delete this file.
