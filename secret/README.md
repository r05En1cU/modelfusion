# secret

This directory is for local secrets and private model configuration.

Tracked files are templates only. Real API keys and private config files should
stay local and must not be committed.

Suggested local files:

```text
secret/
  models.toml
  keys.toml
  keys/
    openai.key
    anthropic.key
    minimax.key
    deepseek.key
```

Bootstrap from templates:

```powershell
Copy-Item secret/models.example.toml secret/models.toml
Copy-Item secret/keys.example.toml secret/keys.toml
Copy-Item secret/keys/openai.key.example secret/keys/openai.key
Copy-Item secret/keys/anthropic.key.example secret/keys/anthropic.key
Copy-Item secret/keys/minimax.key.example secret/keys/minimax.key
Copy-Item secret/keys/deepseek.key.example secret/keys/deepseek.key
```

Then edit the local files:

- `secret/models.toml`: provider, model, agent, and fusion configuration.
- `secret/keys.toml`: key registry. Providers reference entries through `api_key_ref`.
- `secret/keys/*.key`: raw API key values.

Recommended shape:

```toml
# secret/models.toml
[secrets]
keys_file = "keys.toml"

[[providers]]
id = "openai-fast"
kind = "openai-compatible"
model = "gpt-4o-mini"
api_key_ref = "openai-primary"

[[providers]]
id = "openai-reasoning"
kind = "openai-compatible"
model = "gpt-4o"
api_key_ref = "openai-primary"
```

```toml
# secret/keys.toml
[[keys]]
id = "openai-primary"
provider = "openai"
file = "keys/openai.key"

[[keys]]
id = "minimax-anthropic-primary"
provider = "minimax"
file = "keys/minimax.key"

[[keys]]
id = "deepseek-primary"
provider = "deepseek"
file = "keys/deepseek.key"

[[keys]]
id = "openai-backup"
provider = "openai"
env = "OPENAI_BACKUP_API_KEY"
```

`keys_file` is resolved relative to `models.toml`. Key `file` paths are resolved
relative to `keys.toml`.
