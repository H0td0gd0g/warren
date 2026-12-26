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
sudo apt install fzf xclip    # 依存: fzf(選択), xclip(クリップボード)
```

## 使い方

- `warren` … 親 REPL を起動。プロンプトに現在地を表示:`warren <project>/<host> as <user> >`
  Tab 補完(動詞→名詞→既存のプロジェクト/ホスト/アカウント/変数名)と履歴・行編集あり。
- `create child` … 子ターミナルを開く。環境に応じて自動で開き先を選ぶ:
  **tmux 内なら新しい tmux ウィンドウ**(`WARREN_TMUX=pane` でペイン分割)、GUI があれば
  別ウィンドウ(`x-terminal-emulator` 既定、`WARREN_TERMINAL` で変更)、どちらも無ければ
  現在のターミナル。親の設定を環境変数で継承し、親側の変更は起動中の子にも次プロンプトで
  反映(削除した変数は unset)。
- `warren <cmd> …` … 子や通常シェルからも同じ設定を操作できる。
- REPL 内で `help`、`exit` で終了。

### スコープ(msfconsole 風)

変数は3段で、内側が優先されます: `global < project < host`。

```
set <KEY> [= value]            # 現在の host(RHOST, DOMAIN, DC など)
set project <KEY> [= value]    # 現在のプロジェクト全ホスト共通
set global  <KEY> [= value]    # 全プロジェクト共通(LHOST など)
unset [project|global] <KEY>
show                           # 現在地と実効環境を表示(秘密値マスク)
```

- `DOMAIN` を set すると `realm` を自動で大文字化して出力。
- `LHOST` は未設定なら `tun0` から自動取得。`set global LHOST <ip>` で固定も可。
- `PATH` / `HOME` / `USER` 等の上書きは拒否。ユーザー名には `RUSER`。

### セッション例

```
warren - > create project lab
warren lab > create host dc01
warren lab/dc01 > set RHOST 10.10.10.5
warren lab/dc01 > set DOMAIN corp.local          # realm=CORP.LOCAL
warren lab/dc01 > set global LHOST 10.10.15.20
warren lab/dc01 > create account svc_sql          # 非表示でパス/ハッシュ入力
warren lab/dc01 > use account svc_sql             # RUSER/PASS/HASH/KRB5CCNAME
warren lab/dc01 as svc_sql > show
warren lab/dc01 as svc_sql > create child          # dc01 を引き継いだ子
warren lab/dc01 as svc_sql > export lab.json       # 秘密値は含めない
```

### コマンド一覧

```
projects : create project <n>   use project <n>   list projects   remove project <n>
           export [path]        import <path>                 # 現在のプロジェクト ⇔ JSON
           shellenv [project]                                 # eval 用の export 行を出力(1回)
           hook [zsh]                                         # 全シェル常時ライブ反映のフック
hosts    : create host <n>      use host <n>      list hosts    remove host <n>
options  : set [global|project] <KEY> [= value]   unset [global|project] <KEY>   show
accounts : create account <n>   add password|hash <acct> [v]   add ticket <acct> <ccache>
           use account <n>      list accounts     remove account <n>
lists    : create list <n> --kind user|pass       add item <list> <v>
           list lists           remove list <n>               # -U/-P 用のパスを返す
tools    : add command --name <n> --tool <t> --template '<cmd>'
           search [word]        remove command <n>            # 子では Ctrl-o で挿入
servers  : create server [dir]  list servers      remove server <id>
children : create child [name]  list children     remove child <n>
```

- `find-command` 相当は `search`。選んだコマンドは `$RHOST` 等を**変数名のまま**挿入(自動実行しない)。
- `create server` は LHOST 限定・指定ディレクトリ外は配信せず、選んだファイルの
  wget/curl/iwr/certutil を生成して xclip でコピー。
- コマンド集は `~/.config/warren/commands.toml`(手編集可)。

## tmux / 既存シェルで使う

tmux は「サーバ起動時の環境」を新ペインに配るため、**warren より先に起動していた
tmux サーバで開いた生のシェルには warren の環境が入りません**(tmux の仕様)。使い方:

- tmux 内で warren を起動し `create child` する → 新しい tmux ウィンドウにランチャー経由で
  env を注入するので、サーバの新旧に関係なく確実に反映されます(推奨)。
- 既に開いているシェルに **1回だけ**流し込みたいとき:

  ```bash
  eval "$(warren shellenv)"          # 現在のプロジェクトの env をその場に読み込む
  eval "$(warren shellenv Puppet)"   # プロジェクト名を指定も可
  ```

- **全シェルで常時ライブ反映**したいとき(tmux ペイン含む)。`~/.zshrc` に1行:

  ```bash
  eval "$(warren hook zsh)"
  ```

  これで、どのシェルでも現在プロジェクトの env が毎プロンプトで反映されます
  (`use project` / `set` した変更も次プロンプトで追従)。warren の子シェルでは
  二重適用を避けるため自動で無効化されます。`~/.zshrc` は warren が勝手に書き換え
  ないので、この1行は自分で追記してください。

## JSON エクスポート/インポート

`export [path]` で**現在のプロジェクト**(env / hosts / accounts / lists / 選択状態)を
JSON 化。`import <path>` で復元。**password/hash の値は含めません**(持っているかの真偽と
ユーザ名・ticket パスのみ)。インポート後に `add password|hash` で入れ直してください。

## 安全性

設定は `~/.config/warren/`(dir 700 / file 600)。秘密値は引数・ログ・REPL 履歴に残さず、
非表示入力・`list`/`show` でマスク。シェルへ渡す値は常にクォート(空白・引用符・`$`・
日本語も安全)。設定は flock で排他し一時ファイルからの rename で原子的に書き込む。
※ state.toml 内の password/hash は平文で保存されます(暗号化なし)。
Kerberos 設定・DC 時刻同期は warren では行わず、別の `krb-setup` が `DOMAIN` / `DC` /
`realm` / `KRB5CCNAME` を読んで実施する前提。

## ビルド・テスト

```bash
cargo build --release
cargo test
cargo clippy --all-targets -- -D warnings
```

## ライセンス

Apache License 2.0 — [LICENSE](LICENSE) / [NOTICE](NOTICE)
