# Third-party material in the program

Rust crates are listed by `Cargo.lock`, not here. This file lists what is **bundled into the `nexus` binary as data**.

## Inter (the control panel's font)

Two files of the Inter typeface, Latin subset, regular (400) and medium (500). Inter is by The Inter Project Authors, SIL Open Font License 1.1 (full text below; it is also next to the files as `nexus-rs/crates/nexus-app/assets/fonts/OFL.txt`).

Source: the official `@fontsource/inter` npm package, version 5.3.2 (licence field `OFL-1.1`).

- Tarball: <https://registry.npmjs.org/@fontsource/inter/-/inter-5.3.2.tgz>
- npm integrity: `sha512-I+pXQo1WKffhFiryhbijhnUhoTYAy5WXaAXrRWe7VzMFEKUyQEnSrbNB3IogsYpw1rD0RUNm5SzrV5CCuBMQ7w==`
- Tarball SHA-256: `1bfd2e0c28f3de8d2b7eb73b5e5d1aca4ac3ebccf75372a590c6b780f403b713`

| Bundled file | Made from (inside the package) | SHA-256 of the source | SHA-256 of the bundled file |
| --- | --- | --- | --- |
| `assets/fonts/Inter-Regular-latin.ttf` | `files/inter-latin-400-normal.woff` | `e20fa0b4fd2dd26e4d14b3ac3cc922509c3a63fa5e910e90c614544aa042dd45` | `d3641a4ba1f6c109b1ef87b3cd32262b4a10dec9e61274dd749bdd3f75437d91` |
| `assets/fonts/Inter-Medium-latin.ttf` | `files/inter-latin-500-normal.woff` | `9b42c108da48b5ed55a3072e815ffee2d271562e6c0dd6998910e8f9c09e0a3d` | `c0d48da478ee6c4272c934fc1fd4f3beaa6ee1c64c60ffa37374aa8dbe2807a5` |

**What was done to them.** iced's font loader reads TrueType, not WOFF. A WOFF 1.0 file is the same font with each table compressed with zlib, so `assets/fonts/woff-to-ttf.mjs` (Node, no packages) inflates each table and writes them back as a plain TrueType file. No glyph, metric or name was changed. The Latin subset is the one `@fontsource` publishes (basic Latin, Latin-1, common punctuation, the euro sign and a few symbols); characters outside it (for example Arabic) are drawn by a system font. To check or redo it: `node assets/fonts/woff-to-ttf.mjs inter-latin-400-normal.woff Inter-Regular-latin.ttf`, then compare the SHA-256.

The medium file's family name is "Inter Medium" (that is how the source names it), so the panel asks for the medium weight by that name (`style::MEDIUM`).

The licence text of the `@fontsource/inter` package and of the upstream release (`rsms/inter` v4.1, `LICENSE.txt`) is the same SIL OFL 1.1 (the upstream copy differs by one ampersand in a heading).

### SIL Open Font License 1.1

```text
Copyright 2016 The Inter Project Authors (https://github.com/rsms/inter) Inter-Italic[opsz,wght].ttf: Copyright 2016 The Inter Project Authors (https://github.com/rsms/inter)

This Font Software is licensed under the SIL Open Font License, Version 1.1.
This license is copied below, and is also available with a FAQ at:
http://scripts.sil.org/OFL


-----------------------------------------------------------
SIL OPEN FONT LICENSE Version 1.1 - 26 February 2007
-----------------------------------------------------------

PREAMBLE
The goals of the Open Font License (OFL) are to stimulate worldwide
development of collaborative font projects, to support the font creation
efforts of academic and linguistic communities, and to provide a free and
open framework in which fonts may be shared and improved in partnership
with others.

The OFL allows the licensed fonts to be used, studied, modified and
redistributed freely as long as they are not sold by themselves. The
fonts, including any derivative works, can be bundled, embedded,
redistributed and/or sold with any software provided that any reserved
names are not used by derivative works. The fonts and derivatives,
however, cannot be released under any other type of license. The
requirement for fonts to remain under this license does not apply
to any document created using the fonts or their derivatives.

DEFINITIONS
"Font Software" refers to the set of files released by the Copyright
Holder(s) under this license and clearly marked as such. This may
include source files, build scripts and documentation.

"Reserved Font Name" refers to any names specified as such after the
copyright statement(s).

"Original Version" refers to the collection of Font Software components as
distributed by the Copyright Holder(s).

"Modified Version" refers to any derivative made by adding to, deleting,
or substituting -- in part or in whole -- any of the components of the
Original Version, by changing formats or by porting the Font Software to a
new environment.

"Author" refers to any designer, engineer, programmer, technical
writer or other person who contributed to the Font Software.

PERMISSION & CONDITIONS
Permission is hereby granted, free of charge, to any person obtaining
a copy of the Font Software, to use, study, copy, merge, embed, modify,
redistribute, and sell modified and unmodified copies of the Font
Software, subject to the following conditions:

1) Neither the Font Software nor any of its individual components,
in Original or Modified Versions, may be sold by itself.

2) Original or Modified Versions of the Font Software may be bundled,
redistributed and/or sold with any software, provided that each copy
contains the above copyright notice and this license. These can be
included either as stand-alone text files, human-readable headers or
in the appropriate machine-readable metadata fields within text or
binary files as long as those fields can be easily viewed by the user.

3) No Modified Version of the Font Software may use the Reserved Font
Name(s) unless explicit written permission is granted by the corresponding
Copyright Holder. This restriction only applies to the primary font name as
presented to the users.

4) The name(s) of the Copyright Holder(s) or the Author(s) of the Font
Software shall not be used to promote, endorse or advertise any
Modified Version, except to acknowledge the contribution(s) of the
Copyright Holder(s) and the Author(s) or with their explicit written
permission.

5) The Font Software, modified or unmodified, in part or in whole,
must be distributed entirely under this license, and must not be
distributed under any other license. The requirement for fonts to
remain under this license does not apply to any document created
using the Font Software.

TERMINATION
This license becomes null and void if any of the above conditions are
not met.

DISCLAIMER
THE FONT SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO ANY WARRANTIES OF
MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT
OF COPYRIGHT, PATENT, TRADEMARK, OR OTHER RIGHT. IN NO EVENT SHALL THE
COPYRIGHT HOLDER BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
INCLUDING ANY GENERAL, SPECIAL, INDIRECT, INCIDENTAL, OR CONSEQUENTIAL
DAMAGES, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
FROM, OUT OF THE USE OR INABILITY TO USE THE FONT SOFTWARE OR FROM
OTHER DEALINGS IN THE FONT SOFTWARE.
```
