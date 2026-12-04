# Updates and release signing

containr updates itself from release binaries published for Linux on x86-64
and arm64. The update feed is the first source; the GitHub releases API is
the fallback so a website or Cloudflare outage does not make updates
unavailable.

## Release feed

The website worker serves a normalized feed from
`https://containr.svk77.com`:

- `GET /api/releases` returns:

```json
{
  "schema_version": 1,
  "generated_at": "2026-12-04T00:00:00.000Z",
  "releases": [
    {
      "version": "0.1.17-alpha",
      "tag": "v0.1.17-alpha",
      "prerelease": true,
      "name": "v0.1.17-alpha",
      "notes": "markdown release notes",
      "published_at": "2026-10-08T00:00:00Z",
      "html_url": "https://github.com/suryavirkapur/containr/releases/tag/v0.1.17-alpha",
      "assets": {
        "linux-amd64": {
          "url": "https://github.com/.../containr-linux-amd64",
          "sha256_url": "https://github.com/.../containr-linux-amd64.sha256",
          "signature_url": "https://github.com/.../containr-linux-amd64.sig"
        }
      }
    }
  ]
}
```

`version` never starts with `v`. `signature_url` is present only when the
release has a `.sig` asset. `sha256_url` can be absent for malformed or
incomplete releases, in which case containr cannot install that release.

- `GET /api/releases/latest?channel=stable` returns
  `{ "schema_version": 1, "generated_at": "...", "channel": "stable", "release": ... }`
  for the newest non-prerelease release, or 404 when none exists.
- `GET /api/releases/latest?channel=prerelease` considers both stable and
  prerelease tags.
- Other channel values are a 400. A 502 only happens when the worker has
  never stored a feed and GitHub can't be reached.

A cron trigger refreshes the feed from GitHub every 10 minutes and stores it
in Workers KV; requests are answered from KV, so containr servers never wait
on GitHub or hit its rate limit. If the stored feed is older than 30 minutes
(the cron has been failing), a request tries one inline refresh and serves
the stored copy if that fails too. GitHub limits unauthenticated calls per
egress IP, and Cloudflare's IPs are shared, so set a read-only token with
`wrangler secret put GITHUB_TOKEN` if refreshes keep failing with 403.

## Configuration

```toml
[updates]
repo = "suryavirkapur/containr"
feed_url = "https://containr.svk77.com/api/releases"
channel = "stable"
check_interval_hours = 6
auto_install = false
allow_unsigned = false
```

- `repo`: GitHub `owner/repo` fallback source.
- `feed_url`: normalized feed URL. Set it empty to use GitHub directly.
- `channel`: `stable` or `prerelease`.
- `check_interval_hours`: periodic background checks. `0` disables the
  background task; the Server page can still check manually.
- `auto_install`: opt-in automatic installation. It uses the same checksum,
  signature and binary-version verification as a manual install and only
  starts when no deployment is running. Every skip and install is logged.
- `allow_unsigned`: emergency escape hatch described below. Keep it `false`.

The Server page's **Check for updates** button passes `force=true` to
`GET /api/system/update`. Without that parameter the API returns the cached
background result when one exists.

## Channels and prerelease tags

`stable` normally means stable releases only. There is one deliberate
compatibility rule: when the currently installed containr is itself a
semver prerelease (for example `0.1.17-alpha`), the stable channel also
considers prereleases. This keeps existing alpha installations informed
while the project has no stable releases. As soon as such a server reaches
a stable version, it becomes stable-only. `channel = "prerelease"` always
considers both stable and prerelease versions, regardless of the installed
version.

A tag with a semver prerelease component is treated as a prerelease even
if the GitHub release checkbox was not set.

## ML-DSA-65 signatures

Releases can carry a base64 ML-DSA-65 signature in
`containr-linux-<arch>.sig`. The signature is over the exact binary bytes.
ML-DSA-65 is a FIPS 204 parameter set and matches containr's post-quantum
direction. The crate is pure Rust and works in the static musl release
build; OpenSSL and aws-lc are not involved.

The verifying public key is embedded in the binary from
`crates/containr-crypto/release-signing.pub`, which holds the production
key. A build with an empty file logs a warning and skips signature
verification. With a key embedded:

- a missing `.sig` asset makes the updater refuse the binary;
- an invalid or wrong-key signature makes the updater refuse the binary;
- `updates.allow_unsigned = true` bypasses this refusal for recovery or for
  development builds;
- sha256 verification is always still required.

`install.sh` is intentionally POSIX sh and does not implement ML-DSA. It
keeps sha256 verification; signature enforcement belongs to the containr
updater.

## Creating the production key

Do this once, locally, after this change is merged. Do not commit the
private key.

```sh
containr release-keygen --output containr-release-signing.key \
  > release-signing.pub
```

The private key file contains the base64-encoded 32-byte ML-DSA seed and is
created with mode 0600. Store it in a password manager or offline backup.
Then:

1. Put the single line from `release-signing.pub` into
   `crates/containr-crypto/release-signing.pub` and commit that public key.
2. In the GitHub repository settings, create the secret
   `CONTAINR_RELEASE_SIGNING_KEY` with the single base64 line inside
   `containr-release-signing.key` (not the public key).
3. Delete local copies that are not part of your offline backup.

When the secret is present, the release workflow signs every binary and
uploads `containr-linux-<arch>.sig` next to the `.sha256` file. When it is
absent, the workflow emits a notice and publishes unsigned binaries.

Signing a binary manually looks like this:

```sh
containr release-sign containr-linux-amd64 \
  --key containr-release-signing.key
# writes containr-linux-amd64.sig
```

## Key rotation

Old servers only trust the public key embedded in the binary they run, so
rotation needs a transition release:

1. Generate the new key pair with `release-keygen`.
2. Commit the new public key in `release-signing.pub`.
3. Publish a transition release while the GitHub secret still contains the
   old private seed. Old servers accept this release with the old key, and
   the new binary they install now contains the new public key.
4. After operators have had time to install the transition release, replace
   `CONTAINR_RELEASE_SIGNING_KEY` with the new private seed. Later releases
   are signed by the new key and accepted by servers that installed the
   transition release.
5. Keep the old private key offline until the transition fleet is gone.

Servers that skip the transition release cannot verify the new-key releases.
They can install the transition manually, or temporarily set
`updates.allow_unsigned = true` for one recovery update and then set it
back to `false`.
