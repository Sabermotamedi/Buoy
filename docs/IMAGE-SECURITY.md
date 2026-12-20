# Docker Image Security Issues

Image: `sabermm/buoy:latest` (Docker Hub), built by `.github/workflows/release.yml`.

## Current state

- SLSA provenance v1 attestation attached for `linux/amd64` and `linux/arm64` (default from `docker/build-push-action@v6`).

## Issues

### 1. No SBOM attached — fixed (`sbom: true` added to `release.yml`, applies from the next release tag)

The image has no software bill of materials, so consumers cannot see which packages and dependencies it contains.

**Fix:** add `sbom: true` to the "Build and push by digest" step in `release.yml`.

### 2. Image and attestations are not signed — fixed (keyless cosign signing in the `merge` job, applies from the next release tag)

The provenance is not cryptographically signed. Docker Hub warns that it is displayed as-is and unverified, so its authenticity cannot be confirmed.

**Fix:** sign the image with cosign (keyless, via GitHub OIDC) in the `merge` job after the manifest is pushed. This requires the `id-token: write` permission.

### 3. No vulnerability scan — fixed (Trivy scan in the CI `docker` job, fails on fixable HIGH/CRITICAL)

No Docker Scout (or other scanner) results are shown for the image, and CI does not scan it before publishing.

**Fix:** enable Docker Scout on the Docker Hub repository, or add a scan step (e.g. `docker/scout-action` or Trivy) to the release workflow.
