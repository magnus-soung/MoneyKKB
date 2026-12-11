#!/usr/bin/env bash
# Builds MoneyKKB in release mode and installs it for the current user.
# Run it from anywhere:  bash scripts/install-local.sh
set -euo pipefail

cd "$(dirname "$0")/.."

cargo build --release

install -Dm755 target/release/moneykkb "$HOME/.local/bin/moneykkb"

config_dir="${XDG_CONFIG_HOME:-$HOME/.config}/moneykkb"
mkdir -p "$config_dir"
chmod 700 "$config_dir"

if [ ! -f "$config_dir/.env" ]; then
  if [ -f .env ]; then
    install -m600 .env "$config_dir/.env"
    echo "Copied .env to $config_dir/.env"
  else
    echo "No .env found. Create $config_dir/.env from .env.example before starting the app."
  fi
fi

mkdir -p "$HOME/.local/share/applications"
sed "s|@BIN@|$HOME/.local/bin/moneykkb|" packaging/moneykkb.desktop \
  > "$HOME/.local/share/applications/moneykkb.desktop"

echo "Installed. Start it from the application menu (MoneyKKB) or run: moneykkb"
echo "If 'moneykkb' is not found, add ~/.local/bin to your PATH."
