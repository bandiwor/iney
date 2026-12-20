# `.iney` Editor & LSP Support

This directory ships IDE language assets for Sass-style `.iney` UI files:

- `syntaxes/iney.tmLanguage.json` — TextMate grammar for VS Code, Zed, Sublime Text, and JetBrains IDEs.
- `language-configuration.json` — comment, bracket, and indentation rules.

## Connecting the built-in LSP (`iney lsp`)

Build or install `iney-cli`:

```bash
cargo install --path crates/iney-cli
```

Then configure your editor's LSP client to spawn `iney lsp` over stdio for `*.iney` files. It provides:

- Live inline syntax, indentation, property, and `@t("...")` missing-translation diagnostics;
- Context-aware autocomplete for built-in tags, properties, and `locales/*.json` i18n keys;
- Hover documentation for tags/properties and live translation previews;
- Go-to-definition from PascalCase component tags to `#[component]` Rust functions in `src/`.
