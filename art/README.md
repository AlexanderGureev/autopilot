# The Autopilot site

From the root of the repository run `make landing` and open [127.0.0.1:8000](http://127.0.0.1:8000/). The Russian page is at [/ru/](http://127.0.0.1:8000/ru/). You need Python 3. To choose another port use `make landing PORT=8001`.

| What changes | Files |
| --- | --- |
| Sections, navigation, quick start | [index.html](../docs/index.html), [style.css](../docs/style.css) |
| The conversation and the terminal | [chat.js](../docs/chat.js), [run.js](../docs/run.js) |
| The camera, the sound, the power switch | [site.js](../docs/site.js), the coordinates `rooms` |
| The sandbox with some of the TOML rules | [workbench.js](../docs/workbench.js) |
| Russian wording | [site.toml](../locales/ru/site.toml), words of the CLI in [messages.toml](../locales/ru/messages.toml) |
| The shaft, the light and the machines | [Autopilot.blend](Autopilot.blend), [factory.js](../docs/factory.js). If the silhouette changes, update the outline `workshop` |

## Two languages

`docs/index.html` is a template. English is written in it and in the scripts, and [pages.py](../tools/pages.py) builds a static page for each language. A phrase is `{{Get started}}` in the page and `tr('Queued')` in a script. The demos repeat the CLI, so their words come from the same catalogue.

- After a change run `./tools/landing --check`. It finds a phrase without a translation and a translation that nobody uses.
- For static hosting run `./tools/landing --build DIRECTORY`. Pages does the same with the version of the latest stable release and whole addresses.

## Checking

- Turn on reduced motion. In the sandbox `checks` has to end with `✓ Completed`. If you change the first line to `version = 2`, the run is blocked.
- Compare the sandbox examples with the CLI. In `examples/checks` run `autopilot plan --workflow checks`. For `implement-heavy`, in the development example with Git set up, use `autopilot add 010 --workflow implement-heavy --dry-run`. A queue starts without `--workflow`.
- After publishing, [verify the quick start in both languages](../docs/release.md#verification-and-recovery).

## Graphics

Rendering the light from Blender 5.2 and packing the background from the root of the project need Blender and cwebp.

```sh
mkdir -p target
blender --background --factory-startup art/Autopilot.blend -o "$PWD/target/shaft-" -F PNG -f 1
cwebp -q 95 -m 6 -sharp_yuv target/shaft-0001.png -o docs/assets/shaft.webp
```

- `hero-bg.jpg` is the static background without JavaScript. `og-en.jpg` and `og-ru.jpg` are pictures of the first screen, 1200 × 630.
- For the header of a README start `make landing` and open [banner.html](http://127.0.0.1:8000/banner.html?t=3.1) or [ru/banner.html](http://127.0.0.1:8000/ru/banner.html?t=3.1). The parameter `t` chooses the frame in seconds. Take a picture of `.banner`, 1280 × 480, with a transparent background and `deviceScaleFactor: 2`. Compare the heading with the site.

```sh
cwebp -q 90 -alpha_q 100 -m 6 -sharp_yuv banner.png -o docs/assets/banner.webp
cwebp -q 90 -alpha_q 100 -m 6 -sharp_yuv banner.ru.png -o docs/assets/banner.ru.webp
```

## The recording in the README

[demo.tape](demo.tape) records a real `ap demo` session of the 10-demo gallery (starting `feature`, previewing the checked plan of `agents`, starting `issues`, and returning to the finished `feature` result) in a temporary HOME with [VHS](https://github.com/charmbracelet/vhs). Record both editions again when the gallery screen or the first demos change. Run this in the root of the project.

```sh
cargo build --release --locked
AUTOPILOT_LANG=en vhs -o docs/assets/demo.gif art/demo.tape
AUTOPILOT_LANG=ru vhs -o docs/assets/demo.ru.gif art/demo.tape
```

## The Orca panel in the README

The picture comes from the demo queue of the [plugin](https://github.com/AlexanderGureev/orca-autopilot). Take it again when the panel changes. Run this in the plugin's folder with its [development setup](https://github.com/AlexanderGureev/orca-autopilot/blob/main/DEVELOPMENT.md) and put the files into `docs/assets/` here.

```sh
LOCALE=en node dev/tour.mts readme
LOCALE=ru node dev/tour.mts readme
cwebp -q 90 -alpha_q 100 -m 6 -sharp_yuv dev/shots/readme-en.png -o orca.webp
cwebp -q 90 -alpha_q 100 -m 6 -sharp_yuv dev/shots/readme-ru.png -o orca.ru.webp
```
