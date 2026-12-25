# warren

ペンテスター向けのターミナル環境マネージャ。OSCP などのラボと、許可を得た
ペネトレーションテストでの利用を想定しています。環境変数・認証情報・対象ホスト
をプロジェクト単位でまとめ、子ターミナルに自動反映し、よく使うコマンドと
HTTP 配信を手早く呼び出します。

## 使い方

```
warren              # 親 REPL を起動
warren <cmd> ...    # 子シェルや通常シェルからワンショット実行(同じ設定を共有)
```

コマンドは「動詞-名詞」。動詞は `add` / `create` / `list` / `remove` / `use` /
`find` のみ。REPL で `help` を実行すると一覧が出ます。

### 基本の流れ

```
create-project lab        # プロジェクト作成(最初の1つは自動で選択)
add-env RHOST 10.10.10.5  # 値を省略すると非表示入力
create-child              # いまのプロジェクトを引き継いだ子 zsh に入る
                          # 抜けると親 REPL に戻る
```

- `create-account` / `add-password` / `add-hash` / `add-ticket` / `use-account`
  — `use-account` で `RUSER` / `PASS` / `HASH` / `KRB5CCNAME` を反映。
- `create-host <fqdn> [--dc --domain <d>]` / `use-host` — `RHOST` を設定。
  `--dc` なら `DOMAIN` / `DC` / `realm`(ドメイン名を大文字化)も出力。
  `--domain` は `--dc` 付きホストにだけ許可。
- `create-list --kind user|pass` / `add-item` — ファイルに書き出し、
  nmap 等に `-U` / `-P` で渡せるパスを返す。
- `find-command [word]` — fzf でコマンドを選ぶ。子シェルでは `Ctrl-o` で
  選んだコマンドをプロンプトに挿入(自動実行せず、`$RHOST` 等は変数名のまま)。
- `create-server [dir]` — 空きポートで LHOST のみにバックグラウンド配信し、
  選んだファイルの wget / curl / iwr / certutil を生成して xclip でコピー。

## 設計上のポイント

- **子シェル**: tmux や別端末を使わず、現在のターミナルで zsh を直接 spawn
  する。spawn 処理は `ChildSpawner` trait で抽象化(将来 tmux 等を追加可能)。
- **ライブ反映**: 親の変更はプロジェクトごとのスナップショット
  (`~/.config/warren/run/`)に書かれ、専用 `ZDOTDIR` の `precmd` フックが
  mtime を見て次プロンプトで再読込する。削除した変数は `unset`。ユーザーの
  `~/.zshrc` は変更せず、そのまま読み込む。
- **プロジェクト固定**: 子は生成時のプロジェクトに固定。親が `use-project` で
  切り替えても既存の子の変数は変わらない。
- **LHOST**: 保存せず `tun0` から毎回取得。無ければインターフェースを選ぶ。
- **システム変数の保護**: `PATH` / `HOME` / `USER` などは上書きを拒否。
  ユーザー名には `RUSER` を使う。
- **Kerberos**: warren は設定・DC 時刻同期を行わない。別途の `krb-setup` が
  warren の出す `DOMAIN` / `DC` / `realm` / `KRB5CCNAME` を読んで実施する前提。

## 安全性

- 設定は `~/.config/warren/`(ディレクトリ 700、ファイル 600)。
- パスワード・ハッシュ・チケットは秘密値扱い。`list-*` では伏せ、非表示入力で
  受け取り、REPL 履歴には残さない。
- シェルに渡す値は必ず単一引用符でクォート(空白・引用符・`$`・日本語も安全)。
- 設定ファイルは flock で排他し、一時ファイルからの rename で原子的に書き込む。
- コマンド集(`commands.toml`)は手で編集できる TOML。nmap / ffuf / gobuster /
  nxc / evil-winrm / ligolo-ng の初期データ付き。

## ビルド・テスト

```
cargo build --release
cargo test        # 空白/引用符/$/日本語が子に正しく渡ることも検証
cargo clippy --all-targets -- -D warnings
```

対象環境: Kali Linux、zsh、X11。`fzf`(`find-command` / `create-server` の
ファイル選択)と `xclip`(クリップボード)が必要です。

## ライセンス

Apache License 2.0。[LICENSE](LICENSE) と [NOTICE](NOTICE) を参照。
