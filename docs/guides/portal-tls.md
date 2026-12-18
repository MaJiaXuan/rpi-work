# WorkrPi download certificate trust

**English** · [简体中文](portal-tls.zh-CN.md)

The executing node makes HTTPS requests to the [resource catalog](portal-resources.md). Configure trust on the computer making the requests.

## Use a dedicated download CA

Go to **Settings → Download Network**. Turn on **Trust Only a Selected CA for Downloads**, then choose **Choose PEM File** under **CA Certificate**. WorkrPi saves the switch and the path on this computer and applies them to new downloads. Choose a PEM file containing your CA's public certificate. Keep the private key separate and protect the PEM file from unauthorized changes.

Exclusive download trust uses only the selected trust anchors and still verifies the certificate chain, hostname and validity period. It rejects plaintext downloads, certificate errors and missing or invalid CA files. It also disables download fallbacks and GitHub accelerators. Public sources need a certificate that chains to one of the selected anchors.

The policy covers the resource catalog, desktop plugin downloads, app and rpi runtime updates, and Package and Skill downloads. The node passes verified bundles to the local installer over loopback. WorkrPi blocks external installers that cannot enforce the same trust policy. Model requests, browser traffic, remote-session connections and requests independently made by plugins or the rpi CLI have their own trust settings.

A certificate failure can indicate HTTPS interception, an expired certificate, or a server configuration error. Verify the server and its CA through a trusted channel. The warning cannot identify software running on the computer.

## Headless nodes and enforced settings

To enforce strict trust on a node, set both variables before launching it. On macOS or Linux, use:

```sh
export RPI_WORK_TLS_TRUST=exclusive
export RPI_CA_BUNDLE_FILE=/etc/workrpi/my-root-ca.pem
rpi-work serve
```

In Windows PowerShell, use:

```powershell
$env:RPI_WORK_TLS_TRUST = 'exclusive'
$env:RPI_CA_BUNDLE_FILE = 'C:\ProgramData\WorkrPi\my-root-ca.pem'
rpi-work serve
```

For desktop use, fully quit WorkrPi before launching it with these variables. The environment locks the switch and supplies its own CA file. Configure each remote node independently.

## Compatibility mode

When exclusive download trust is off and `RPI_WORK_TLS_TRUST` is unset, downloads can use bundled WebPKI roots and system roots. `SSL_CERT_FILE` or `SSL_CERT_DIR` can replace the platform source. Set `RPI_CA_BUNDLE_FILE` alone to append a trusted PEM bundle of up to 4 MiB. Invalid explicit bundles block client creation. To restore the defaults, turn off exclusive download trust, remove any trust overrides from the launch environment, and restart the process.
