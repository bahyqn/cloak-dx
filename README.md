## This library just a dioxus practice demo in linux

### Serving Your App

Run the following command in the root of your project to start developing with the default platform:

```bash
dx serve
```

To run for a different platform, use the `--platform platform` flag. E.g.
```bash
dx serve --platform desktop
```


### Build Your App
```bash
dx bundle --desktop --release --package-types deb
```

`--release` is required for distributable packages: a debug bundle keeps
WebView devtools enabled, so right-clicking the app shows Reload / Inspect
Element. Release builds disable that menu automatically.

### Build an Arch Linux package

Install `base-devel`, `binutils`, and `libarchive` on Arch Linux. Then run:

```bash
dx bundle --desktop --release --package-types deb
cd packaging/arch
makepkg -si


pkgver=$(sed -n 's/^pkgver=//p' packaging/arch/PKGBUILD) && rm -f "packaging/cdx_${pkgver}_amd64.deb" && dx bundle --desktop --release --package-types deb && cp target/dx/cdx/bundle/linux/deb/cdx_${pkgver}_amd64.deb packaging/arch/cdx_${pkgver}_amd64.deb && cd packaging/arch && makepkg -f -cC
```

The generated package is written to `packaging/arch/` as a `.pkg.tar.zst` file. In VS Code, the `dx build arch` task runs the Debian bundle step and builds the Arch package without installing it.