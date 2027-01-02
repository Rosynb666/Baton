param(
    [ValidatePattern('^\d+\.\d+\.\d+$')]
    [string]$Version = "0.4.3",
    [switch]$SkipTests,
    [switch]$SkipSmoke,
    [switch]$SkipZip
)

$ErrorActionPreference = "Stop"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$RootDir = Split-Path -Parent $PSScriptRoot
$Target = "x86_64-pc-windows-msvc"
$TargetDir = Join-Path $RootDir "target"

function Invoke-Smoke([string]$Directory) {
    $ScriptPath = Join-Path $Directory "qa\smoke.py"
    & $Python @PythonArgs $ScriptPath
    if ($LASTEXITCODE -ne 0) { throw "冒烟验证失败 $ScriptPath" }
}

Write-Host "==> [1/6] 检查 Windows 构建环境"
foreach ($Tool in @("node", "npm.cmd", "rustc", "cargo")) {
    if (-not (Get-Command $Tool -CommandType Application -ErrorAction SilentlyContinue)) {
        throw "未检测到 $Tool，请安装 Node.js LTS 及 Rust MSVC 工具链。"
    }
}
if (-not $SkipSmoke) {
    $PythonArgs = @()
    if (Get-Command py.exe -ErrorAction SilentlyContinue) {
        $Python = "py.exe"
        $PythonArgs = @("-3")
    } elseif (Get-Command python.exe -ErrorAction SilentlyContinue) {
        $Python = "python.exe"
    } else {
        throw "请安装 Python 3。若要明确跳过冒烟验证，请传入 -SkipSmoke。"
    }
    & $Python @PythonArgs -c "import sys; sys.exit(int(sys.version_info < (3, 9)))"
    if ($LASTEXITCODE -ne 0) { throw "需要 Python 3.9 或更高版本。" }
}

Push-Location -LiteralPath $RootDir
try {
    Write-Host "==> [2/6] 安装前端依赖并构建 web/dist"
    Push-Location -LiteralPath (Join-Path $RootDir "web")
    try {
        npm.cmd ci
        if ($LASTEXITCODE -ne 0) { throw "npm ci 失败" }
        if (-not $SkipTests) {
            npm.cmd test
            if ($LASTEXITCODE -ne 0) { throw "前端测试失败" }
        }
        npm.cmd run build
        if ($LASTEXITCODE -ne 0) { throw "前端构建失败" }
        node scripts/notices.cjs --check
        if ($LASTEXITCODE -ne 0) { throw "前端第三方声明未更新" }
    } finally {
        Pop-Location
    }

    Write-Host "==> [3/6] 检查 Rust 后端"
    if (-not $SkipTests) {
        cargo test --workspace --locked --target $Target --target-dir $TargetDir
        if ($LASTEXITCODE -ne 0) { throw "cargo test 失败" }
    }

    Write-Host "==> [4/6] 编译 Windows x86_64 发行版"
    # Invalidate cached rust-embed output after Vite changes asset names.
    (Get-Item -LiteralPath "crates\baton-server\src\main.rs").LastWriteTime = Get-Date
    # Cargo's unit separator keeps each path intact even when it contains spaces.
    $OldFlags = $env:CARGO_ENCODED_RUSTFLAGS
    $Flags = @()
    if ($OldFlags) {
        $Flags += $OldFlags
    } elseif ($env:RUSTFLAGS) {
        $Flags += ($env:RUSTFLAGS.Trim() -split '\s+')
    }
    $CargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $HOME ".cargo" }
    $Flags += @(
        "--remap-path-prefix=$HOME=/build",
        "--remap-path-prefix=$CargoHome=/cargo",
        "--remap-path-prefix=$RootDir=/baton"
    )
    try {
        $env:CARGO_ENCODED_RUSTFLAGS = $Flags -join [char]31
        cargo build --release --locked --bin baton --target $Target --target-dir $TargetDir
        if ($LASTEXITCODE -ne 0) { throw "cargo build 失败" }
    } finally {
        $env:CARGO_ENCODED_RUSTFLAGS = $OldFlags
    }

    $ReleaseExe = Join-Path $TargetDir "$Target\release\baton.exe"
    $ActualVersion = & $ReleaseExe --version
    if ($LASTEXITCODE -ne 0 -or $ActualVersion -ne "baton $Version") {
        throw "版本不匹配。期望 baton $Version，实际为 $ActualVersion。"
    }

    $BinDir = Join-Path $RootDir "bin"
    [IO.Directory]::CreateDirectory($BinDir) | Out-Null
    Copy-Item -LiteralPath $ReleaseExe -Destination (Join-Path $BinDir "baton.exe") -Force
    $TsDir = Join-Path $RootDir "web\node_modules\typescript"
    Copy-Item -LiteralPath (Join-Path $TsDir "lib\typescript.js") -Destination (Join-Path $BinDir "typescript.cjs") -Force
    Copy-Item -LiteralPath (Join-Path $TsDir "LICENSE.txt") -Destination (Join-Path $BinDir "TypeScript-LICENSE.txt") -Force
    Copy-Item -LiteralPath (Join-Path $TsDir "ThirdPartyNoticeText.txt") -Destination (Join-Path $BinDir "TypeScript-NOTICES.txt") -Force

    Write-Host "==> [5/6] 检查 CLI 和内嵌页面"
    if (-not $SkipSmoke) { Invoke-Smoke $RootDir }

    Write-Host "==> [6/6] 打包 Windows 便携版"
    if (-not $SkipZip) {
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        $DistDir = Join-Path $RootDir "dist"
        $PkgName = "baton-v$Version-windows-x86_64"
        $WorkDir = Join-Path $DistDir ([guid]::NewGuid().ToString("N"))
        $StageDir = Join-Path $WorkDir $PkgName
        $Candidate = Join-Path $WorkDir "$PkgName.zip"
        $ZipPath = Join-Path $DistDir "$PkgName.zip"
        try {
            foreach ($SubDir in @("bin", "qa", "web", "examples\worktree-review\fixture")) {
                [IO.Directory]::CreateDirectory((Join-Path $StageDir $SubDir)) | Out-Null
            }
            $Checksums = foreach ($File in @(
                "bin\baton.exe", "bin\typescript.cjs", "bin\TypeScript-LICENSE.txt", "bin\TypeScript-NOTICES.txt",
                "start.bat", "start.ps1", "README.md", "README_EN.md", "CHANGELOG.md", "CONTRIBUTING.md", "LICENSE", "NOTICE.txt", "THIRD_PARTY_RUST.txt",
                "web\THIRD_PARTY_NOTICES.txt", "qa\smoke.py", "qa\README.md",
                "examples\worktree-review\README.md", "examples\worktree-review\README_EN.md",
                "examples\worktree-review\setup.py", "examples\worktree-review\worktree-review.baton.json",
                "examples\worktree-review\fixture\shipping.py", "examples\worktree-review\fixture\test_shipping.py",
                "examples\worktree-review\fixture\apply_fixture_patch.py"
            )) {
                $Dest = Join-Path $StageDir $File
                Copy-Item -LiteralPath (Join-Path $RootDir $File) -Destination $Dest
                $Hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $Dest).Hash.ToLowerInvariant()
                $Hash + "  " + $File.Replace("\", "/")
            }
            [IO.File]::WriteAllText(
                (Join-Path $StageDir "SHA256SUMS.txt"), ($Checksums -join "`n") + "`n", [Text.Encoding]::ASCII
            )
            [IO.Compression.ZipFile]::CreateFromDirectory(
                $StageDir, $Candidate, [IO.Compression.CompressionLevel]::Optimal, $true
            )
            if (-not $SkipSmoke) {
                $Extracted = Join-Path $WorkDir "verify package"
                [IO.Compression.ZipFile]::ExtractToDirectory($Candidate, $Extracted)
                Invoke-Smoke (Join-Path $Extracted $PkgName)
            }
            [IO.File]::Copy($Candidate, $ZipPath, $true)
            $ZipHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $ZipPath).Hash.ToLowerInvariant()
            [IO.File]::WriteAllText("$ZipPath.sha256", "$ZipHash  $PkgName.zip`n", [Text.Encoding]::ASCII)
            Write-Host "[完成] $ZipPath" -ForegroundColor Green
        } finally {
            if (Test-Path -LiteralPath $WorkDir) {
                Remove-Item -LiteralPath $WorkDir -Recurse -Force
            }
        }
    }
    Write-Host "[完成] $BinDir\baton.exe" -ForegroundColor Green
} finally {
    Pop-Location
}
