<#
.SYNOPSIS
1620kHz-Windows-App（Rust 版）のリリース作業を 1 コマンドで実行します。

.DESCRIPTION
  1. Cargo.toml の [package] version を更新
  2. 起動中の target\release\1620kHz-Windows-App.exe を終了
  3. cargo test --release を実行
  4. cargo build --release を実行（アイコン・マニフェスト・WebView2LoaderStatic を同梱）
  5. 生成された exe を検証（ファイル名 / サイズ / 更新時刻 / SHA256）
  6. 追跡ファイルの変更をコミットし、軽量タグを作成して main とタグを push
  7. GitHub Release を下書きで作成 → exe を添付 → 公開（Pre-release）

.PARAMETER Version
  リリースするバージョン。数字のみの x.y.z 形式（例: 0.5.1）。

.PARAMETER Notes
  リリースノート本文。省略時は前回タグとの Full Changelog リンクを自動生成します。

.PARAMETER DryRun
  ビルドと検証のみ行い、コミット / タグ / push / Release 作成は行いません。
  Cargo.toml と Cargo.lock は元に戻します。

.PARAMETER Force
  続行確認のプロンプトを省略します。

.EXAMPLE
  .\release.ps1 0.5.1

.EXAMPLE
  .\release.ps1 0.5.1 -DryRun

.NOTES
  実行ポリシーで止められる場合は次のように実行してください:
	powershell -ExecutionPolicy Bypass -File .\release.ps1 0.5.1
#>
[CmdletBinding()]
param(
	[Parameter(Mandatory = $true, Position = 0)]
	[string]$Version,

	[string]$Notes = "",

	[switch]$DryRun,

	[switch]$Force
)

$ErrorActionPreference = "Continue"

# ---- 設定 ----
$RepoRoot	  = $PSScriptRoot
if (-not $RepoRoot) { $RepoRoot = (Get-Location).Path }
$ExeName	   = "1620kHz-Windows-App.exe"
$ReleaseDir	= Join-Path $RepoRoot "target\release"
$ExePath	   = Join-Path $ReleaseDir $ExeName
$CargoTomlPath = Join-Path $RepoRoot "Cargo.toml"
$CargoLockPath = Join-Path $RepoRoot "Cargo.lock"
$MinExeSizeMB  = 1
$IsPrerelease  = $true
$Lf			= [Environment]::NewLine

function Write-Step([string]$Message) {
	Write-Host ""
	Write-Host "==> $Message" -ForegroundColor Cyan
}

function Write-Info([string]$Message) {
	Write-Host "	$Message"
}

function Fail([string]$Message) {
	Write-Host ""
	Write-Host "[ERROR] $Message" -ForegroundColor Red
	exit 1
}

function Run-Git([string[]]$GitArgs) {
	$out = & git @GitArgs 2>&1
	return (($out | ForEach-Object { $_.ToString() }) -join $Lf)
}

function Assert-Git([string[]]$GitArgs) {
	$text = Run-Git $GitArgs
	if ($LASTEXITCODE -ne 0) {
		Fail ("git " + ($GitArgs -join " ") + " に失敗しました。" + $Lf + $text)
	}
	return $text
}

function Get-ReleaseAppProcesses {
	$processName = [System.IO.Path]::GetFileNameWithoutExtension($ExeName)
	return @(Get-Process -Name $processName -ErrorAction SilentlyContinue | Where-Object {
		try {
			return [string]::Equals($_.Path, $ExePath, [System.StringComparison]::OrdinalIgnoreCase)
		} catch {
			return $false
		}
	})
}

function Stop-RunningReleaseApp {
	# ビルド成果物の exe は起動中だと削除・上書きできない（cargo clean / link が失敗する）。
	# 同じパスの exe だけを対象にし、別の場所に置かれたインストール版には触れない。
	$running = Get-ReleaseAppProcesses
	if ($running.Count -eq 0) {
		Write-Info "$ExeName は起動していません"
		return
	}
	$ids = ($running | ForEach-Object { $_.Id }) -join ", "
	Write-Info "起動中の $ExeName を終了します (PID: $ids)"
	foreach ($proc in $running) {
		try {
			Stop-Process -Id $proc.Id -Force -ErrorAction Stop
		} catch {
			Fail "起動中の $ExeName (PID: $($proc.Id)) を終了できませんでした。手動で終了してから再実行してください。$Lf$($_.Exception.Message)"
		}
	}
	$deadline = (Get-Date).AddSeconds(10)
	while ((Get-ReleaseAppProcesses).Count -gt 0 -and (Get-Date) -lt $deadline) {
		Start-Sleep -Milliseconds 200
	}
	$alive = Get-ReleaseAppProcesses
	if ($alive.Count -gt 0) {
		$aliveIds = ($alive | ForEach-Object { $_.Id }) -join ", "
		Fail "起動中の $ExeName (PID: $aliveIds) が終了しません。手動で終了してから再実行してください。"
	}
	Start-Sleep -Milliseconds 300
}

$committed		 = $false
$originalBytes	 = $null
$originalLockBytes = $null
$tomlEncoding	  = $null

Push-Location $RepoRoot
try {
	# ---------------------------------------------------------------
	Write-Step "前提の確認"
	# ---------------------------------------------------------------
	foreach ($cmd in @("git", "gh", "cargo")) {
		if (-not (Get-Command $cmd -ErrorAction SilentlyContinue)) {
			Fail "$cmd が見つかりません。PATH を確認してください。"
		}
	}
	& gh auth status > $null 2>&1
	if ($LASTEXITCODE -ne 0) {
		Fail "gh CLI が未認証です。先に 'gh auth login' を実行してください。"
	}
	Write-Info "git / gh / cargo すべて利用可能、gh 認証済み"

	# リポジトリ名が変更されていても GitHub API が確実に解決できるよう、
	# リモート URL ではなく gh が返す現在の正式な nameWithOwner を使う。
	$repoSlug = (& gh repo view --json nameWithOwner -q .nameWithOwner 2>$null | Out-String).Trim()
	if (-not $repoSlug) {
		Fail "GitHub リポジトリを特定できませんでした。gh repo view を確認してください。"
	}
	Write-Info "リポジトリ: $repoSlug"

	if ($Version -notmatch '^\d+\.\d+\.\d+$') {
		Fail "バージョンは数字のみの x.y.z 形式で指定してください（例: 0.5.1）。"
	}
	$tagName = $Version

	$branch = (Assert-Git @("rev-parse", "--abbrev-ref", "HEAD")).Trim()
	if ($branch -ne "main") {
		Fail "main ブランチで実行してください（現在: $branch）。"
	}

	# ---------------------------------------------------------------
	Write-Step "リモートの最新状態を取得"
	# ---------------------------------------------------------------
	Assert-Git @("fetch", "origin", "--tags", "--prune") | Out-Null

	& git rev-parse -q --verify "refs/tags/$tagName" > $null 2>&1
	if ($LASTEXITCODE -eq 0) {
		Fail "タグ $tagName はローカルに既に存在します。"
	}
	$remoteTag = & git ls-remote --tags origin "refs/tags/$tagName" 2>$null
	if ($remoteTag) {
		Fail "タグ $tagName は GitHub に既に存在します。"
	}
	Write-Info "タグ $tagName は未使用"

	# ---------------------------------------------------------------
	Write-Step "Cargo.toml の [package] version を更新"
	# ---------------------------------------------------------------
	$originalBytes = [System.IO.File]::ReadAllBytes($CargoTomlPath)
	$hasBom = ($originalBytes.Length -ge 3 -and $originalBytes[0] -eq 0xEF -and $originalBytes[1] -eq 0xBB -and $originalBytes[2] -eq 0xBF)
	$tomlEncoding = New-Object System.Text.UTF8Encoding($hasBom)
	$originalText = [System.IO.File]::ReadAllText($CargoTomlPath, $tomlEncoding)
	if (Test-Path -LiteralPath $CargoLockPath) {
		$originalLockBytes = [System.IO.File]::ReadAllBytes($CargoLockPath)
	}

	$blockRx = [regex]'(?ms)^\[package\]\r?\n(.*?)(?=^\[|\z)'
	$blockMatch = $blockRx.Match($originalText)
	if (-not $blockMatch.Success) { Fail "Cargo.toml に [package] セクションが見つかりませんでした。" }
	$block = $blockMatch.Groups[1]
	$versionRx = [regex]'(?m)^(\s*version\s*=\s*")([^"]+)(")'
	$m = $versionRx.Match($block.Value)
	if (-not $m.Success) { Fail "Cargo.toml の [package] に version が見つかりませんでした。" }
	$oldValue = $m.Groups[2].Value
	if ($oldValue -eq $Version) { Fail "バージョンは既に $Version です。別のバージョンを指定してください。" }
	$newBlock = $block.Value.Substring(0, $m.Index) + $m.Groups[1].Value + $Version + $m.Groups[3].Value + $block.Value.Substring($m.Index + $m.Length)
	$newText = $originalText.Substring(0, $block.Index) + $newBlock + $originalText.Substring($block.Index + $block.Length)
	[System.IO.File]::WriteAllText($CargoTomlPath, $newText, $tomlEncoding)
	Write-Info "package.version: $oldValue  ->  $Version"

	# ---------------------------------------------------------------
	Write-Step "コミット対象の確認"
	# ---------------------------------------------------------------
	$trackedChanges = (Assert-Git @("status", "--porcelain", "-uno")).Trim()
	$untrackedFiles = (Assert-Git @("ls-files", "--others", "--exclude-standard")).Trim()
	# Rust プロジェクトの構成ファイルは下の「コミットとタグ作成」で明示的に git add する。
	$untrackedFiles = (($untrackedFiles -split "\r?\n") | Where-Object {
		$_ -and $_ -notmatch '^(\.cargo/|src/|Cargo\.toml$|Cargo\.lock$|app\.manifest$|build\.rs$)'
	}) -join "`n"
	if ($trackedChanges) {
		Write-Host "追跡ファイルの変更（コミットされます）:"
		$trackedChanges -split "\r?\n" | ForEach-Object { Write-Host "	$_" }
	} else {
		Write-Info "追跡ファイルに変更はありません"
	}
	if ($untrackedFiles) {
		Write-Host ""
		Write-Host "未追跡ファイル（コミットされません）:"
		$untrackedFiles -split "\r?\n" | ForEach-Object { Write-Host "	$_" }
	}

	# ---------------------------------------------------------------
	Write-Step "起動中の $ExeName を確認"
	# ---------------------------------------------------------------
	# アプリを起動したままリリースすると cargo clean が「アクセスが拒否されました」で失敗する。
	Stop-RunningReleaseApp

	# ---------------------------------------------------------------
	Write-Step "cargo clean --release -p highwayradio-windows-app"
	# ---------------------------------------------------------------
	# 過去の DryRun などの成果物が残っていても、今回のバージョンで必ず再リンクする。
	& cargo clean --release -p highwayradio-windows-app
	if ($LASTEXITCODE -ne 0) { Fail "cargo clean に失敗しました。" }
	$buildStart = Get-Date

	# ---------------------------------------------------------------
	Write-Step "cargo test --release"
	# ---------------------------------------------------------------
	& cargo test --release
	if ($LASTEXITCODE -ne 0) { Fail "cargo test --release に失敗しました。" }

	# ---------------------------------------------------------------
	Write-Step "cargo build --release（win-x64）"
	# ---------------------------------------------------------------
	& cargo build --release
	if ($LASTEXITCODE -ne 0) { Fail "cargo build --release に失敗しました。" }

	# ---------------------------------------------------------------
	Write-Step "生成された exe を検証"
	# ---------------------------------------------------------------
	if (-not (Test-Path -LiteralPath $ExePath)) {
		Fail "exe が見つかりません: $ExePath"
	}
	$exe = Get-Item -LiteralPath $ExePath
	if ($exe.Name -ne $ExeName) { Fail "アセット名が想定と異なります: $($exe.Name)" }
	if ($exe.LastWriteTime -lt $buildStart.AddSeconds(-5)) {
		Fail "exe が今回のビルドで更新されていません（古い成果物の可能性があります）。"
	}
	$sizeMB = [math]::Round($exe.Length / 1MB, 1)
	if ($exe.Length -lt ($MinExeSizeMB * 1MB)) {
		Fail "exe が小さすぎます（$sizeMB MB）。ビルドが完了していない可能性があります。"
	}
	$shaStream = [System.IO.File]::OpenRead($ExePath)
	try {
		$sha256 = [System.Security.Cryptography.SHA256]::Create()
		try {
			$sha = [System.BitConverter]::ToString($sha256.ComputeHash($shaStream)).Replace("-", "")
		} finally {
			$sha256.Dispose()
		}
	} finally {
		$shaStream.Dispose()
	}
	Write-Info "パス   : $ExePath"
	Write-Info ("サイズ : {0:N0} bytes ({1} MB)" -f $exe.Length, $sizeMB)
	Write-Info "SHA256 : $sha"

	# リリースノート
	if (-not $Notes) {
		$prevTag = ""
		$prev = & git describe --tags --abbrev=0 HEAD 2>$null
		if ($LASTEXITCODE -eq 0 -and $prev) { $prevTag = $prev.Trim() }
		if ($prevTag) {
			$Notes = "**Full Changelog**: https://github.com/$repoSlug/compare/$prevTag...$tagName"
		}
	}

	# ---------------------------------------------------------------
	if ($DryRun) {
		Write-Host ""
		Write-Host "----- DryRun: ここから先は実行しません -----" -ForegroundColor Yellow
		Write-Info "commit : $tagName"
		Write-Info "tag	: $tagName（軽量タグ）"
		Write-Info "push   : origin main / origin $tagName"
		Write-Info "release: $tagName（Pre-release）にアセット $ExeName を添付"
		if ($Notes) { Write-Info "notes  : $Notes" }
		Write-Host ""
		return
	}

	# ---------------------------------------------------------------
	if (-not $Force) {
		Write-Host ""
		Write-Host "上記の内容でコミット・タグ作成・push・Release 作成を行います。" -ForegroundColor Yellow
		$answer = Read-Host "続行しますか? (y/N)"
		if ($answer -notmatch '^(y|Y|yes|YES|Yes)$') {
			Write-Host "中止しました。"
			return
		}
	}

	# ---------------------------------------------------------------
	Write-Step "コミットとタグ作成"
	# ---------------------------------------------------------------
	Assert-Git @("add", "-u") | Out-Null
	Assert-Git @("add", "Cargo.toml", "Cargo.lock", ".cargo", "app.manifest", "build.rs", "src") | Out-Null
	Assert-Git @("commit", "-m", $tagName) | Out-Null
	$committed = $true
	Assert-Git @("tag", $tagName) | Out-Null
	Write-Info "commit / tag 完了"

	# ---------------------------------------------------------------
	Write-Step "push"
	# ---------------------------------------------------------------
	& git push origin main
	if ($LASTEXITCODE -ne 0) { Fail "git push origin main に失敗しました。" }
	& git push origin $tagName
	if ($LASTEXITCODE -ne 0) { Fail "git push origin $tagName に失敗しました。" }
	Write-Info "push 完了"

	# ---------------------------------------------------------------
	Write-Step "GitHub Release を作成（下書き → アセット添付 → 公開）"
	# ---------------------------------------------------------------
	$notesFile = Join-Path $env:TEMP ("1620khz-release-notes-" + $tagName + ".md")
	$utf8NoBom = New-Object System.Text.UTF8Encoding($false)
	[System.IO.File]::WriteAllText($notesFile, $Notes, $utf8NoBom)

	try {
		$createArgs = @("release", "create", $tagName, "--repo", $repoSlug, "--title", $tagName, "--draft", "--notes-file", $notesFile)
		if ($IsPrerelease) { $createArgs += "--prerelease" }
		& gh @createArgs
		if ($LASTEXITCODE -ne 0) { throw "gh release create に失敗しました。" }

		& gh release upload $tagName $ExePath --repo $repoSlug --clobber
		if ($LASTEXITCODE -ne 0) { throw "gh release upload に失敗しました。" }

		& gh release edit $tagName --repo $repoSlug --draft=false
		if ($LASTEXITCODE -ne 0) { throw "gh release edit --draft=false に失敗しました。" }
	} catch {
		$msg = $_.Exception.Message
		Write-Host ""
		Write-Host "[WARN] $msg" -ForegroundColor Yellow
		Write-Host "コミットとタグ $tagName は push 済みです。リリース作成だけをやり直すには:" -ForegroundColor Yellow
		Write-Host "  gh release delete $tagName --repo $repoSlug --yes"
		Write-Host ("  gh release create " + $tagName + " --repo " + $repoSlug + " --title " + $tagName + " --prerelease --notes-file " + '"' + $notesFile + '"')
		Write-Host ("  gh release upload " + $tagName + " " + '"' + $ExePath + '"' + " --repo " + $repoSlug)
		Write-Host ("  gh release edit " + $tagName + " --repo " + $repoSlug + " --draft=false")
		exit 1
	} finally {
		Remove-Item -LiteralPath $notesFile -Force -ErrorAction SilentlyContinue
	}

	# ---------------------------------------------------------------
	Write-Step "完了確認"
	# ---------------------------------------------------------------
	$json = (& gh release view $tagName --repo $repoSlug --json tagName,isDraft,isPrerelease,url,assets | Out-String)
	$rel = $json | ConvertFrom-Json
	Write-Info ("URL	  : " + $rel.url)
	Write-Info ("Pre	  : " + $rel.isPrerelease)
	foreach ($a in $rel.assets) {
		Write-Info ("Asset	: " + $a.name + "  (" + ("{0:N0}" -f $a.size) + " bytes)")
		if ($a.digest) {
			$expected = "sha256:" + $sha.ToLower()
			if ($a.digest -eq $expected) {
				Write-Info "Digest   : ローカルと一致"
			} else {
				Write-Info ("Digest   : " + $a.digest + "  (ローカルと不一致!)")
			}
		}
	}
	Write-Host ""
	Write-Host "リリース $tagName が完了しました。" -ForegroundColor Green
} finally {
	if (-not $committed -and $null -ne $originalBytes) {
		[System.IO.File]::WriteAllBytes($CargoTomlPath, $originalBytes)
		if ($null -ne $originalLockBytes) {
			[System.IO.File]::WriteAllBytes($CargoLockPath, $originalLockBytes)
		}
		Write-Host ""
		Write-Host "Cargo.toml / Cargo.lock を元に戻しました（作業ツリーは変更前の状態）。" -ForegroundColor Yellow
	}
	Pop-Location
}
