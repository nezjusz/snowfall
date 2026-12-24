# Snowfall

Snow over your Windows desktop. Run `snowfall.exe`; clicks pass straight through the snow.

- Sweep the mouse through falling snow or the pile at the bottom to push it around.
- Snow settles on the tops of windows and slides off when they close. Maximised windows are skipped.
- Click the snowflake icon near the clock for settings; right-click it to pause or quit.
- Settings are saved in `%APPDATA%\Snowfall\settings.txt`.

Build with `cargo build --release`, test with `cargo test`. If the build says a path cannot be
found, the folder path is too long: move the project somewhere shorter, such as `C:\dev\snowfall`.
`snowfall.exe --stats > stats.txt` logs frame rate and cost once a second.

## Releases

Every push is checked by CI. To publish a release, set the version in `Cargo.toml`, push it, then
open Actions > Release > Run workflow on GitHub. That creates the tag too. Pushing the tag yourself also works:

    git tag v0.1.0
    git push origin v0.1.0
