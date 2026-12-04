# Sharing a project preview

Install a current version of [cloudflared](https://developers.cloudflare.com/tunnel/downloads/)
once. On macOS with Homebrew, run `brew install cloudflared`. GX looks for
`cloudflared` on your PATH and in standard install locations.

Open the Run menu and choose **Share** beside a local web target. GX starts
the target if needed, waits for its loopback HTTP server, and enables **Copy**
once the public HTTPS address responds. Cloudflare Quick Tunnels require no
account and assign a new `trycloudflare.com` address each time. If the system
resolver cannot find the new hostname, GX checks it using Cloudflare DNS over
HTTPS.

Anyone with the link can access the preview. **End**, stopping the target,
and quitting GX all close the tunnel. Quick Tunnels are for temporary
development previews.
