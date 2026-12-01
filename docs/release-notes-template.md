# Release Notes — VirtualSSD {{VERSION}}

**Company:** Chaudary Global · **Developer:** Ahmad Abdullah Chaudary · **Country:** PK

---

## Downloads

| Asset | Description |
|---|---|
| `VirtualSSD-setup.exe` | NSIS installer. Runs the setup wizard, registers the Start Menu shortcut and the uninstaller. |
| `VirtualSSD.msi` | MSI installer for managed and enterprise deployment. |
| `VirtualSSD-portable.zip` | Portable bundle with no installation at all: `VirtualSSD.exe` and `WebView2Loader.dll`. |
| `VirtualSSD.exe` | The bare executable. It needs `WebView2Loader.dll` next to it; use the portable zip unless you already have the DLL. |

The executable and both installers carry the same Authenticode signature. The
executable's file and product version is `{{VERSION}}`. The MSI and NSIS
formats accept only a three-part version, so the installers report `1.0.0`;
the release tag `v{{VERSION}}` identifies the build. The portable archive is
not itself signable; the executable inside it is signed.

## Verification

Before installing, confirm who signed the file:

```powershell
$sig = Get-AuthenticodeSignature .\VirtualSSD-setup.exe
$sig.Status
$sig.SignerCertificate.Subject
```

The signer subject is
`CN=Ahmad Abdullah Chaudary, O=Chaudary Global, C=PK`. This release is signed
with the project's self-signed certificate, so `Status` reads `UnknownError`
until that certificate is trusted on your machine: the chain does not reach a
trusted root. That is not the same as an unsigned file, which reports
`NotSigned` and has no signer certificate. Import the certificate into
`Cert:\CurrentUser\Root` to make the status `Valid`.

> **SmartScreen note.** If Windows SmartScreen shows "Windows protected your PC",
> click **More info** → **Run anyway**. That warning is reputation-based: it
> appears for any newly published binary until Microsoft has seen enough
> downloads. It is not a sign of tampering — verify the signature instead.

## Versioning

The marketing version is `1.0.0`. The build number appended to it (`{{VERSION}}`)
changes with every build and identifies the exact commit the binary was built
from. The same number appears in the executable's Windows file properties, the
application's sidebar footer, `VERSION.txt`, and the release tag. The
installers report the three-part `1.0.0` that their formats accept.

## What is in this release

{{CHANGELOG}}

## System requirements

- Windows 11 x64 or Windows 10 x64 (build 19044 or later)
- The Microsoft Edge WebView2 Runtime (preinstalled on current Windows)
- Administrator privileges for mounting and dismounting VHDX volumes

## First run

1. Launch VirtualSSD. It starts unelevated so provider setup and diagnostics
   work without elevation.
2. Open **Cloud Providers** and add your Google Drive OAuth client and refresh
   token, or your Telegram bot token and storage chat id.
3. Open **Disks & Volumes** and create a disk.
4. Use **Restart as administrator** (header or Settings page) before mounting
   a volume — attaching a VHDX requires elevation.

## Documentation

- [README](https://github.com/ahmad-abdullah-chaudary/virtualssd#readme)
- [Architecture decision record](https://github.com/ahmad-abdullah-chaudary/virtualssd/blob/main/docs/architecture.md)
- [Release process](https://github.com/ahmad-abdullah-chaudary/virtualssd/blob/main/docs/release-process.md)
- [Troubleshooting](https://github.com/ahmad-abdullah-chaudary/virtualssd/blob/main/docs/troubleshooting.md)
