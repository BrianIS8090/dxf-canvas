param([string]$Compiler = $env:DXF_ISCC)
$ErrorActionPreference = 'Stop'
$projectRoot = Split-Path -Parent $PSScriptRoot
if (!('DxfShortcut' -as [type])) { Add-Type -Path "$PSScriptRoot/ShortcutPath.cs" }
$root = [IO.Path]::GetFullPath((Join-Path $projectRoot 'test-output/installer'))
New-Item -ItemType Directory -Path $root -Force | Out-Null
$checks = [Collections.Generic.List[string]]::new()
function Assert-Check([bool]$Condition, [string]$Message) {
  if (!$Condition) { throw $Message }
  $checks.Add($Message)
}
$extensions = @('DXF', 'DWG', 'DXFCANVAS')
$testName = 'DXFCanvasInstallerTest'
$registeredApps = 'HKCU:\Software\RegisteredApplications'

# Различаем отсутствующее значение и пустую строку. Пустой общий ключ после
# удаления допустим. Сами назначения и их контрольные данные в отчёт не выводим.
function Get-RegistrySnapshot([string]$Path, [string]$Except, [switch]$DefaultOnly) {
  if (!(Test-Path -LiteralPath $Path)) { return '[]' }
  $key = Get-Item -LiteralPath $Path
  try {
    $values = @(
      foreach ($name in ($key.GetValueNames() | Sort-Object)) {
        if (($DefaultOnly -and $name -ne '') -or ($Except -and $name -eq $Except)) { continue }
        [ordered]@{
          name = $name
          type = $key.GetValueKind($name).ToString()
          data = $key.GetValue($name, $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
        }
      }
    )
    ConvertTo-Json -InputObject $values -Depth 5 -Compress
  } finally {
    $key.Dispose()
  }
}

function Get-SharedAssociations {
  $state = [ordered]@{}
  foreach ($extension in $extensions) {
    $suffix = '.' + $extension.ToLowerInvariant()
    $classes = "HKCU:\Software\Classes\$suffix"
    $explorer = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\$suffix"
    $state["$suffix выбор пользователя"] = Get-RegistrySnapshot "$explorer\UserChoice"
    $state["$suffix назначение пользователя"] = Get-RegistrySnapshot $classes -DefaultOnly
    $state["$suffix общее назначение"] = Get-RegistrySnapshot "Registry::HKEY_CLASSES_ROOT\$suffix" -DefaultOnly
    $state["$suffix другие программы"] = Get-RegistrySnapshot "$classes\OpenWithProgids" -Except "$testName.$extension"
    foreach ($subkey in @('', '\DefaultIcon', '\shell\open\command')) {
      $state["$suffix основная копия$subkey"] = Get-RegistrySnapshot "HKCU:\Software\Classes\DXFCanvas.$extension$subkey"
    }
  }
  $state['Список других приложений'] = Get-RegistrySnapshot $registeredApps -Except $testName
  $state['Основная копия'] = Get-RegistrySnapshot 'HKCU:\Software\DXFCanvas\Capabilities'
  $state['Форматы основной копии'] = Get-RegistrySnapshot 'HKCU:\Software\DXFCanvas\Capabilities\FileAssociations'
  return $state
}
function Assert-SharedAssociations([string]$Phase) {
  $after = Get-SharedAssociations
  foreach ($label in $before.Keys) {
    Assert-Check ($after[$label] -ceq $before[$label]) "$Phase — $label без изменений"
  }
}

$before = Get-SharedAssociations
$install = Join-Path $root ("Установка с пробелами " + [guid]::NewGuid().ToString('N').Substring(0, 8))
$exe = Join-Path $install 'dxf-canvas.exe'
$uninstaller = Join-Path $install 'unins000.exe'
$registry = "HKCU:\Software\Classes\$testName"
$capabilities = "Software\$testName\Capabilities"
$uninstallKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\$($testName)_is1"
$project = Join-Path $install 'Проект с размерами.dxfcanvas'
$drawing = Join-Path $install 'user-drawing.dxf'
$shortcut = [IO.Path]::GetFullPath((Join-Path ([Environment]::GetFolderPath('Programs')) 'DXF Canvas Installer Test/DXF Canvas Installer Test.lnk'))
if ((Test-Path -LiteralPath $uninstallKey) -or (Test-Path -LiteralPath $shortcut) -or (Test-Path -LiteralPath $install)) {
  throw 'Уже есть тестовая установка или ярлык. Проверка не будет их заменять.'
}
if ((Test-Path -LiteralPath "HKCU:\$capabilities") -or
    ((Test-Path -LiteralPath $registeredApps) -and (Get-Item -LiteralPath $registeredApps).GetValueNames() -contains $testName)) {
  throw 'Имя тестовой копии уже зарегистрировано. Проверка не будет менять существующую запись.'
}
foreach ($extension in $extensions) {
  $key = "HKCU:\Software\Classes\.$($extension.ToLowerInvariant())\OpenWithProgids"
  if ((Test-Path -LiteralPath "$registry.$extension") -or
      ((Test-Path -LiteralPath $key) -and (Get-Item -LiteralPath $key).GetValueNames() -contains "$testName.$extension")) {
    throw "Уже существует регистрация $testName.$extension. Проверка оставит её без изменений."
  }
}
$source = Join-Path $projectRoot 'dist/payload/dxf-canvas.exe'
$sourceHash = (Get-FileHash -LiteralPath $source).Hash
$version = (Get-Item -LiteralPath $source).VersionInfo.ProductVersion
& "$PSScriptRoot/build-installer.ps1" -Compiler $Compiler -TestIdentity -OutputDirectory 'test-output/installer/build'
$installer = Join-Path $root "build/DXF-Canvas-$version-setup-x64.exe"
try {
  foreach ($phase in @('install', 'repair')) {
    $arguments = @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/SP-', "/DIR=`"$install`"", "/LOG=`"$root/$phase.log`"")
    $process = Start-Process -FilePath $installer -ArgumentList $arguments -PassThru -Wait -WindowStyle Hidden
    Assert-Check ($process.ExitCode -eq 0) "$phase : установщик завершился без ошибки"
    Assert-Check ((Get-FileHash -LiteralPath $exe).Hash -eq $sourceHash) "$phase : EXE совпадает с проверенной сборкой"
    Assert-Check ((Get-Item -LiteralPath $exe).VersionInfo.ProductVersion -eq $version) "$phase : версия EXE верна"
    Assert-Check ((Get-ItemProperty $uninstallKey).DisplayVersion -eq $version) "$phase : версия в списке программ верна"
    Assert-Check (Test-Path -LiteralPath $shortcut) "$phase : создан ярлык меню Пуск"
    $target = [DxfShortcut]::Read($shortcut)
    # Shell может вернуть короткое имя 8.3: сравниваем оба пути через файловую систему.
    $filesystem = New-Object -ComObject Scripting.FileSystemObject
    [PSCustomObject]@{ expected=$exe; actual=$target; expected_short=$filesystem.GetFile($exe).ShortPath } |
      ConvertTo-Json | Set-Content -LiteralPath "$root/shortcut-$phase.json" -Encoding UTF8
    Assert-Check (Test-Path -LiteralPath $target) "$phase : цель ярлыка существует"
    Assert-Check ($filesystem.GetFile($target).ShortPath -eq $filesystem.GetFile($exe).ShortPath) "$phase : ярлык ведёт на постоянный путь"
    Assert-Check ((Get-Item -LiteralPath $registeredApps).GetValue($testName) -eq $capabilities) "$phase — зарегистрирована тестовая копия"
    Assert-Check ((Get-Item -LiteralPath "$registry.DXFCANVAS").GetValue('') -eq 'Проект DXF Canvas Installer Test') "$phase — проект зарегистрирован отдельно от основной копии"
    foreach ($extension in $extensions) {
      $command = (Get-Item "$registry.$extension\shell\open\command").GetValue('')
      Assert-Check ($command -eq "`"$exe`" `"%1`"") "$phase : $extension открывается с корректными кавычками"
      $progids = Get-Item "HKCU:\Software\Classes\.$($extension.ToLowerInvariant())\OpenWithProgids"
      Assert-Check ($progids.GetValueNames() -contains "$testName.$extension") "$phase — $extension доступен в «Открыть с помощью»"
      $association = (Get-Item -LiteralPath "HKCU:\$capabilities\FileAssociations").GetValue(".$($extension.ToLowerInvariant())")
      Assert-Check ($association -eq "$testName.$extension") "$phase — $extension доступен для выбора приложения"
      $icon = (Get-Item -LiteralPath "$registry.$extension\DefaultIcon").GetValue('')
      Assert-Check ($icon -eq ('"{0}",0' -f $exe)) "$phase — правильный значок $extension"
    }
    Assert-SharedAssociations $phase
    if ($phase -eq 'install') {
      # Повторная установка обязана восстановить повреждённый файл приложения.
      [IO.File]::WriteAllText($exe, 'repair probe')
      [IO.File]::WriteAllText($drawing, 'user data')
      [IO.File]::WriteAllText($project, 'Контроль сохранности данных проекта')
      $projectHash = (Get-FileHash -LiteralPath $project).Hash
    }
  }
  Assert-Check ((Get-Content -LiteralPath $drawing -Raw) -eq 'user data') 'Повторная установка сохранила посторонний файл'
  Assert-Check ((Get-FileHash -LiteralPath $project).Hash -eq $projectHash) 'Повторная установка сохранила пользовательский проект'
  $process = Start-Process -FilePath $uninstaller -ArgumentList @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/LOG=`"$root/uninstall.log`"") -PassThru -Wait -WindowStyle Hidden
  Assert-Check ($process.ExitCode -eq 0) 'Удаление завершилось без ошибки'
  Assert-Check (!(Test-Path -LiteralPath $exe)) 'Удалён EXE'
  Assert-Check (!(Test-Path -LiteralPath $shortcut)) 'Удалён ярлык'
  Assert-Check (!(Test-Path $uninstallKey)) 'Удалена запись установленной программы'
  foreach ($extension in $extensions) {
    Assert-Check (!(Test-Path "$registry.$extension")) "Удалена регистрация $extension"
    $key = "HKCU:\Software\Classes\.$($extension.ToLowerInvariant())\OpenWithProgids"
    Assert-Check (!(Test-Path -LiteralPath $key) -or (Get-Item -LiteralPath $key).GetValueNames() -notcontains "$testName.$extension") "Удалена запись «Открыть с помощью» для $extension"
  }
  Assert-Check (!(Test-Path -LiteralPath "HKCU:\$capabilities")) 'Удалены возможности тестового приложения'
  Assert-Check (!(Test-Path -LiteralPath $registeredApps) -or (Get-Item -LiteralPath $registeredApps).GetValueNames() -notcontains $testName) 'Удалена запись тестового приложения'
  Assert-SharedAssociations 'Удаление'
  Assert-Check ((Get-Content -LiteralPath $drawing -Raw) -eq 'user data') 'Удаление сохранило посторонний чертёж'
  Assert-Check ((Get-FileHash -LiteralPath $project).Hash -eq $projectHash) 'Удаление сохранило пользовательский проект'
  $checks | ConvertTo-Json | Set-Content -LiteralPath "$root/results.json" -Encoding UTF8
  Write-Output "Проверок установщика пройдено: $($checks.Count)"
} finally {
  if (Test-Path -LiteralPath $exe) {
    if (Test-Path -LiteralPath $uninstaller) {
      Start-Process -FilePath $uninstaller -ArgumentList '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART' -Wait -WindowStyle Hidden
    }
  }
}
