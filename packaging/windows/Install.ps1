#requires -Version 5.1
# SPDX-License-Identifier: MIT
# Skydive for All 0.1.0 - Windows x64, current user only.
param([switch]$NoKey)
Set-StrictMode -Version 3.0
$ErrorActionPreference = 'Stop'

# File APIs below take literal paths. Refuse reparse points (including junctions)
# before inspecting anything under them. Do not follow an existing shortcut.
function Test-Entry([string]$Path, [switch]$Directory) {
    try { $a = [IO.File]::GetAttributes($Path) }
    catch [IO.FileNotFoundException], [IO.DirectoryNotFoundException] { return $false }
    if (($a -band [IO.FileAttributes]::ReparsePoint) -or
        ([bool]($a -band [IO.FileAttributes]::Directory) -ne $Directory.IsPresent)) {
        throw "Unexpected link or file type: $Path"
    }
    if (-not $Directory -and (Get-Item -LiteralPath $Path -Force).LinkType) {
        throw "Unexpected linked file: $Path"
    }
    return $true
}

function Assert-Directory([string]$Path, [switch]$AllowMissing) {
    if ($Path -notmatch '^[A-Za-z]:\\' -or $Path.Substring(2).Contains(':') -or
        [IO.Path]::GetFullPath($Path) -cne $Path) { throw 'Use an absolute local path.' }
    $current = $Path.Substring(0, 3)
    if ([IO.DriveInfo]::new($current).DriveType -ne [IO.DriveType]::Fixed) {
        throw 'Use a local fixed drive, not a network or removable drive.'
    }
    foreach ($part in $Path.Substring(3).Split('\')) {
        $current = [IO.Path]::Combine($current, $part)
        if (-not (Test-Entry $current -Directory)) {
            if ($AllowMissing) { return }
            throw "Missing directory: $current"
        }
    }
}

function New-PrivateDirectory([string]$Path) {
    if (Test-Entry $Path -Directory) { return }
    $acl = [Security.AccessControl.DirectorySecurity]::new()
    $acl.SetAccessRuleProtection($true, $false)
    $user = [Security.Principal.WindowsIdentity]::GetCurrent().User
    $system = [Security.Principal.SecurityIdentifier]::new('S-1-5-18')
    foreach ($sid in $user, $system) {
        $rule = [Security.AccessControl.FileSystemAccessRule]::new(
            $sid, 'FullControl', 'ContainerInherit, ObjectInherit', 'None', 'Allow')
        $acl.AddAccessRule($rule)
    }
    [void][IO.Directory]::CreateDirectory($Path, $acl)
}

function Get-Digest([byte[]]$Bytes) {
    $sha = [Security.Cryptography.SHA256]::Create()
    try { return [BitConverter]::ToString($sha.ComputeHash($Bytes)).Replace('-', '') }
    finally { $sha.Dispose() }
}

function New-Receipt([string[]]$Hashes) {
    return 'skydive-for-all/install-v1:' + ($Hashes -join ':')
}

function Assert-Snapshot([string[]]$Hashes, [string]$Stamp) {
    if (-not $Stamp -and $Hashes.Count -eq 0) { return }
    # Five fixed package files and the Start menu shortcut. No paths from disk.
    if ($Hashes.Count -ne 6 -or $Stamp -cne (New-Receipt $Hashes)) {
        throw 'Existing, incomplete or changed installation. Check the files and Start menu shortcut first.'
    }
}

# Stage alongside the destination. Move never clobbers a new file. Only replace
# an installed package file if its previous digest still agrees with the receipt.
function Write-PackageFile([string]$Path, [byte[]]$Bytes, [string]$Previous = '') {
    if ($Previous -and $Previous -ceq (Get-Digest $Bytes)) { return }
    $tmp = [IO.Path]::Combine([IO.Path]::GetDirectoryName($Path), [guid]::NewGuid().ToString('N') + '.tmp')
    $file = [IO.File]::Open($tmp, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
    try {
        try { $file.Write($Bytes, 0, $Bytes.Length) }
        finally { $file.Dispose() }
        if ($Previous) {
            if (-not (Test-Entry $Path) -or (Get-Digest ([IO.File]::ReadAllBytes($Path))) -cne $Previous) {
                throw "File changed during update: $Path"
            }
            [IO.File]::Replace($tmp, $Path, [NullString]::Value)
        } else {
            [IO.File]::Move($tmp, $Path)
        }
    } finally { [IO.File]::Delete($tmp) }
}

# The app reads data\key.dpapi, which Windows encrypts for this user (DPAPI). The key is
# typed hidden: it is never shown, logged or passed as an argument, nor tested online.
function Add-Key([string]$Data) {
    foreach ($name in 'key.dpapi', 'key.txt') {
        if (Test-Entry ([IO.Path]::Combine($Data, $name))) { Write-Host 'Kept your existing key.'; return }
    }
    Write-Host 'An OpenAI API key is needed to use the app: https://platform.openai.com/api-keys'
    $typed = Read-Host 'Paste it here with a right click and press Enter (it stays hidden; Enter alone skips)' -AsSecureString
    if (-not $typed.Length) { Write-Host 'No key saved. Run setup again to add it.'; return }
    Add-Type -AssemblyName System.Security
    $plain = [byte[]]::new($typed.Length)
    $text = [Runtime.InteropServices.Marshal]::SecureStringToGlobalAllocUnicode($typed)
    try {
        for ($i = 0; $i -lt $plain.Length; $i++) {
            $char = [Runtime.InteropServices.Marshal]::ReadInt16($text, 2 * $i)
            if ($char -lt 33 -or $char -gt 126) { throw 'The key was not saved: it has spaces or symbols that no key has. Run setup again.' }
            $plain[$i] = [byte]$char
        }
        $sealed = [Security.Cryptography.ProtectedData]::Protect($plain, $null, [Security.Cryptography.DataProtectionScope]::CurrentUser)
    } finally {
        [Array]::Clear($plain, 0, $plain.Length)
        [Runtime.InteropServices.Marshal]::ZeroFreeGlobalAllocUnicode($text)
        $typed.Dispose()
    }
    Write-PackageFile ([IO.Path]::Combine($Data, 'key.dpapi')) $sealed
    Write-Host 'Saved your key, encrypted for your Windows user.'
}

function Install-Package {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    if ([Security.Principal.WindowsPrincipal]::new($identity).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
        throw 'Run setup normally, not as administrator.'
    }
    if (-not [Environment]::Is64BitProcess -or $env:PROCESSOR_ARCHITECTURE -ne 'AMD64') {
        throw 'Use Windows x64 and 64-bit Windows PowerShell.'
    }
    $option = [Environment+SpecialFolderOption]::DoNotVerify
    $localApp = [Environment]::GetFolderPath([Environment+SpecialFolder]::LocalApplicationData, $option)
    $menu = [Environment]::GetFolderPath([Environment+SpecialFolder]::Programs, $option)
    if ($localApp -ne $env:LOCALAPPDATA -or $localApp -match '[%,]') {
        throw 'Check your local application data path.'
    }
    Assert-Directory $PSScriptRoot
    Assert-Directory $localApp
    Assert-Directory $menu -AllowMissing
    $root = [IO.Path]::Combine($localApp, 'Programs', 'Skydive for All')
    $data = [IO.Path]::Combine($root, 'data')
    $record = [IO.Path]::Combine($root, '.receipt')
    $link = [IO.Path]::Combine($menu, 'Skydive for All.lnk')
    Assert-Directory $data -AllowMissing

    $names = @('skydive-for-all.exe', 'skydive.ico', 'LICENSE', 'NOTICE', 'THIRD-PARTY.txt')
    $package = @{}
    foreach ($name in $names) {
        $src = [IO.Path]::Combine($PSScriptRoot, $name)
        if (-not (Test-Entry $src)) { throw "Extract the whole ZIP. Missing: $name" }
        $package[$name] = [IO.File]::ReadAllBytes($src)
        if (-not $package[$name].Length) { throw "Empty file: $name" }
    }
    if (Test-Entry $root -Directory) {
        $allowed = $names + @('data', '.receipt')
        foreach ($item in [IO.Directory]::GetFileSystemEntries($root)) {
            if ([IO.Path]::GetFileName($item) -notin $allowed) { throw "Unrecognized file in $root" }
        }
    }
    $old = @()
    foreach ($name in $names) {
        $path = [IO.Path]::Combine($root, $name)
        if (Test-Entry $path) { $old += Get-Digest ([IO.File]::ReadAllBytes($path)) }
    }
    if (Test-Entry $link) { $old += Get-Digest ([IO.File]::ReadAllBytes($link)) }
    $stamp = ''
    if (Test-Entry $record) {
        $stamp = [IO.File]::ReadAllText($record)
        if (-not $stamp) { throw 'Empty installation receipt.' }
    }
    Assert-Snapshot $old $stamp

    [void][IO.Directory]::CreateDirectory($menu)
    New-PrivateDirectory $root
    New-PrivateDirectory $data
    if (-not $stamp) { $shell = New-Object -ComObject WScript.Shell }
    $hashes = @()
    foreach ($name in $names) {
        $previous = if ($stamp) { $old[$hashes.Count] } else { '' }
        Write-PackageFile ([IO.Path]::Combine($root, $name)) $package[$name] $previous
        $hashes += Get-Digest $package[$name]
    }
    if (-not $stamp) {
        $tmp = [IO.Path]::Combine($menu, [guid]::NewGuid().ToString('N') + '.lnk')
        if (Test-Entry $tmp) { throw 'Shortcut staging conflict.' }
        try {
            $shortcut = $shell.CreateShortcut($tmp)
            $shortcut.TargetPath = [IO.Path]::Combine($root, 'skydive-for-all.exe')
            $shortcut.WorkingDirectory = $root
            $shortcut.IconLocation = [IO.Path]::Combine($root, 'skydive.ico') + ',0'
            $shortcut.Description = 'Skydive for All'
            $shortcut.Save()
            [IO.File]::Move($tmp, $link)
        } finally { [IO.File]::Delete($tmp) }
    }
    $hashes += Get-Digest ([IO.File]::ReadAllBytes($link))
    $previous = if ($stamp) { Get-Digest ([Text.Encoding]::ASCII.GetBytes($stamp)) } else { '' }
    Write-PackageFile $record ([Text.Encoding]::ASCII.GetBytes((New-Receipt $hashes))) $previous
    Write-Host "Installed in $root."
    if (-not $NoKey) { Add-Key $data }
    Write-Host 'Open Skydive for All from the Start menu. Restart it if it was already open.'
}

try {
    if ($args.Count) { throw 'Unexpected arguments. Do not pass an API key to setup.' }
    Install-Package
} catch {
    [Console]::Error.WriteLine('Setup stopped: ' + $_.Exception.Message)
    exit 1
}
