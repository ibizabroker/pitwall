# Third-party work

pitwall is under the [MIT licence](LICENSE). This repository also includes the work below, each under its own licence.

| What | Where | Licence | Copyright | Licence text |
|---|---|---|---|---|
| Prices from [LiteLLM](https://github.com/BerriAI/litellm) | `crates/pitwall-core/src/prices.json` | MIT | Copyright (c) 2023 Berri AI | [Below](#mit-licence-for-the-price-data) |
| Prices from [models.dev](https://github.com/sst/models.dev) | `crates/pitwall-core/src/prices.json` | MIT | Copyright (c) 2025 models.dev | [Below](#mit-licence-for-the-price-data) |
| [JetBrains Mono](https://github.com/JetBrains/JetBrainsMono) | `crates/pitwall-cli/src/tui/graphics/font/headline.ttf` | OFL-1.1 | Copyright 2020 The JetBrains Mono Project Authors | [OFL.txt](crates/pitwall-cli/src/tui/graphics/font/OFL.txt) |
| [JetBrains Mono](https://github.com/JetBrains/JetBrainsMono) | `site/fonts/jetbrains-mono.woff2` | OFL-1.1 | Copyright 2020 The JetBrains Mono Project Authors | [jetbrains-mono-LICENSE.txt](site/fonts/jetbrains-mono-LICENSE.txt) |
| [Archivo](https://github.com/Omnibus-Type/Archivo) | `site/fonts/archivo.woff2` | OFL-1.1 | Copyright 2020 The Archivo Project Authors | [archivo-LICENSE.txt](site/fonts/archivo-LICENSE.txt) |
| [Preact](https://github.com/preactjs/preact) | `site/js/vendor/preact.js` | MIT | Copyright (c) 2015-present Jason Miller | [preact-LICENSE.txt](site/js/vendor/preact-LICENSE.txt) |
| [htm](https://github.com/developit/htm) | `site/js/vendor/preact.js` | Apache-2.0 | Copyright 2018 Google Inc. | [htm-LICENSE.txt](site/js/vendor/htm-LICENSE.txt) |

`cargo xtask prices` picks the models pitwall needs from the two price lists and rounds their prices.

## MIT licence for the price data

Copyright (c) 2023 Berri AI

Copyright (c) 2025 models.dev

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
