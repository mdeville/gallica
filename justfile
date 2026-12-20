# Run inside `nix develop` (or with direnv), which provides the tools.

# List the recipes
default:
    @just --list

# Build the whole workspace
build *args:
    cargo build --workspace {{ args }}

# Run the command line or terminal UI, e.g. `just tui info bpt6k961287k`
[positional-arguments]
tui *args:
    @cargo run -p gallica-tui --bin gallica -- "$@"

# Run the MCP server: on stdin and stdout, or over HTTP with `just mcp --listen 127.0.0.1:8080` and a bearer token in GALLICA_MCP_TOKEN
[positional-arguments]
mcp *args:
    @cargo run --quiet -p gallica-tui --bin gallica -- mcp "$@"

# Run the desktop GUI
[positional-arguments]
gui *args:
    @cargo run -p gallica-gui -- "$@"

# Run the tests
[positional-arguments]
test *args:
    @cargo test --workspace "$@"

# Format the Rust and nix files
fmt:
    cargo fmt --all
    nix fmt

# Everything that should pass before a commit; changes no file
check:
    cargo fmt --all --check
    cargo clippy --workspace --all-targets -- -D warnings
    cargo test --workspace
    shellcheck scripts/*.sh

# Remove what the builds left: the cargo target folder and the result links of nix
clean:
    cargo clean
    rm -f result result-*

# Check the dependencies: advisories, licences and sources
deny:
    cargo deny check

# Build the Windows executables with nix, into result-tui and result-gui
windows:
    nix build .#gallica-tui-windows --out-link result-tui
    nix build .#gallica-gui-windows --out-link result-gui

# Build every release binary without publishing
release-dry-run *args:
    scripts/release.sh --dry-run {{ args }}

# Build and publish the GitHub release, e.g. `just release --draft`
release *args:
    scripts/release.sh {{ args }}
