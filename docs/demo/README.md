# The README demo

`demo.tape` records the README's GIF with [VHS](https://github.com/charmbracelet/vhs)
(`brew install vhs`). It must show public data only.

## Rules

- Use `config.toml` here: sections and `[changes]` hold public repos only,
  and `[alerts] on = []`. With alerts on, the built-in `:next` searches
  read your own PRs and add their repos to "my world".
- The tape never opens `:next` or `:ci`: both read your own PRs.
- The header shows the signed-in login.

## Record

From a scratch directory, with a release build of ngt as `ngt` on `PATH`:

```sh
D=$(mktemp -d)
mkdir -p "$D/config" "$D/cache" "$D/state" "$D/bin"
cp docs/demo/config.toml "$D/config/"
ln -s "$PWD/target/release/ngt" "$D/bin/ngt"
export NGT_CONFIG_DIR="$D/config" NGT_CACHE_DIR="$D/cache" NGT_STATE_DIR="$D/state"
export PATH="$D/bin:$PATH" GH_TELEMETRY=0 NGT_NO_UPDATE_NOTIFIER=1
ngt sync --json > /dev/null          # fill the cache first
(cd "$D" && vhs "$OLDPWD/docs/demo/demo.tape")
```

An agent session sets variables that keep the TUI from starting (see
`AGENTS.md`): run VHS without them (`env -u CLAUDECODE …`).

## Check before you commit

1. Only the config's repos are in the cache (the answer must be 0):

   ```sh
   sqlite3 "file:$(find "$D/cache" -name cache.db)?mode=ro" \
     "select count(*) from repos where full_name not in
      ('cli/cli','ratatui/ratatui','helix-editor/helix')"
   ```

2. Look at frames: `ffmpeg -i "$D/demo.gif" -vf fps=1/3 "$D/f%02d.png"`.
3. Make it smaller with a 64-colour palette (32 colours turn CI's green
   grey):

   ```sh
   ffmpeg -i "$D/demo.gif" -vf "split[a][b];[a]palettegen=max_colors=64[p];[b][p]paletteuse=dither=none:diff_mode=rectangle" demo.gif
   ```
