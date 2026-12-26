# warren

<img src="docs/banner.png" alt="warren banner" width="760">

ペンテスター向けのターミナル環境マネージャ。プロジェクト単位で環境変数・認証情報・
対象ホストをまとめ、子ターミナルへ自動反映します。OSCP などのラボと、許可を得た
ペネトレーションテスト向け。対象環境: Kali Linux / zsh / X11。

## インストール

```bash
git clone https://github.com/H0td0gd0g/warren
cd warren
cargo install --path .        # ~/.cargo/bin/warren に入る
```

依存: `zsh`、`fzf`(コマンド/ファイル選択)、`xclip`(クリップボード)。

```bash
sudo apt install fzf xclip
```

## 使い方

- `warren` … 親 REPL を起動。設定はここで行う。
- `create-child` … 別ウィンドウの子ターミナルを開く(親の設定を環境変数で継承。
  親側の変更は起動中の子にも次プロンプトで反映。削除した変数は unset)。
- `warren <cmd> …` … 子や通常シェルからも同じ設定を操作できる。
- REPL 内で `help`、`exit` で終了。

コマンドは「動詞-名詞」。動詞は `create` / `use` / `add` / `list` / `remove` / `find`。

### プロジェクト・環境変数
```
create-project <name>      use-project <name>      list-project    remove-project <name>
add-env <KEY> [VALUE]      list-env                remove-env <KEY>
```
`VALUE` 省略で非表示入力。`list-env` は秘密値をマスク。`PATH`/`HOME`/`USER` 等は上書き不可。

### 認証情報  → `use-account` で `RUSER` `PASS` `HASH` `KRB5CCNAME` を反映
```
create-account <name>      add-password <name> [v]   add-hash <name> [v]
add-ticket <name> <ccache> list-account              remove-account <name>   use-account <name>
```
パスワード/ハッシュ/チケットは秘密値(非表示入力・マスク・履歴保持)。

### ホスト  → `use-host` で `RHOST`(DC なら `DOMAIN` `DC` `realm` も)を反映
```
create-host <fqdn> [--dc --domain <d>]   list-host   remove-host <fqdn>   use-host <fqdn>
```
`--domain` は `--dc` 付きのみ。`realm` はドメイン名を大文字化。

### リスト(スプレー/総当り)  → `-U`/`-P` 用のパスを返す
```
create-list <name> --kind user|pass      add-item <list> <v>      list-list   remove-list <name>
```

### コマンド集(`~/.config/warren/commands.toml`、手編集可)
```
add-command --name <n> --tool <t> --template '<cmd>'     find-command [word]     remove-command <n>
```
`find-command` は fzf で選択。子シェルでは **Ctrl-o** でプロンプトに挿入(自動実行せず、`$RHOST` 等は変数名のまま)。

### HTTP サーバ(ペイロード配信)
```
create-server [dir]        list-server        remove-server <id>
```
LHOST(tun0)限定・指定ディレクトリ外は配信しない。選んだファイルの
wget/curl/iwr/certutil を生成して xclip でコピー。

### 子ターミナル
```
create-child [name]        list-child         remove-child <name>
```

## 安全性

設定は `~/.config/warren/`(dir 700 / file 600)。秘密値は引数・ログ・REPL 履歴に残さず、
シェルへ渡す値は常にクォート(空白・引用符・`$`・日本語も安全)。設定は flock で排他し
一時ファイルからの rename で原子的に書き込む。Kerberos 設定・DC 時刻同期は warren では
行わず、別の `krb-setup` が `DOMAIN` / `DC` / `realm` / `KRB5CCNAME` を読んで実施する前提。

## ビルド・テスト

```bash
cargo build --release
cargo test
cargo clippy --all-targets -- -D warnings
```

## ライセンス

Apache License 2.0 — [LICENSE](LICENSE) / [NOTICE](NOTICE)
