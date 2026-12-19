# Window icon

`window-icon-64.rgba` is the control panel's window icon: 64 by 64 pixels, raw RGBA
(4 bytes a pixel, 16 384 bytes in all, no header). It is `packaging/icons/128x128.png`
scaled down, kept as raw pixels so the program needs no image decoder for it.

To make it again after changing the artwork:

```sh
python3 -c "from PIL import Image; open('crates/nexus-app/assets/window-icon-64.rgba','wb').write(Image.open('packaging/icons/128x128.png').convert('RGBA').resize((64,64), Image.LANCZOS).tobytes())"
```

# Fonts

`fonts/` holds Inter (regular and medium, Latin subset) for the control panel, with its licence (`OFL.txt`) and the one-file script that unpacked the WOFF files from `@fontsource/inter` into TrueType. Where the files came from, their SHA-256 and the licence are in `docs/third-party.md`.
