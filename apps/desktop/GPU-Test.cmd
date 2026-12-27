@echo off
setlocal EnableExtensions DisableDelayedExpansion
set "client=%~dp0sivryn-desktop.exe"
set "report=%~dp0GPU-Bericht.txt"
set "work=%TEMP%\Sivryn-GPU-%RANDOM%-%RANDOM%"
if not exist "%client%" (
    echo Bitte das ZIP komplett entpacken und GPU-Test.cmd neben sivryn-desktop.exe starten.
    pause
    exit /b 1
)
if exist "%report%" set "report=%~dp0GPU-Bericht-%RANDOM%.txt"
> "%report%" echo Sivryn GPU-Test
if errorlevel 1 (
    echo Bitte den Test in einem beschreibbaren Ordner ausfuehren.
    pause
    exit /b 1
)
mkdir "%work%" || exit /b 1
echo Sivryn testet die Grafikausgabe. Bitte das Fenster offen lassen.
call :probe Automatisch
call :probe DirectX12-Sparmodus dx12 low
call :probe DirectX12-Leistung dx12 high
call :probe Vulkan-Sparmodus vulkan low
call :probe Vulkan-Leistung vulkan high
>> "%report%" echo Alle Tests beendet.
echo Fertig. Der Bericht liegt neben GPU-Test.cmd.
exit /b 0

:probe
setlocal
echo Test %1
>> "%report%" echo.
>> "%report%" echo === %1 ===
rem Each process writes only its own probe logs, even if a driver crashes.
set "LOCALAPPDATA=%work%\%1"
if not "%2"=="" (
    set "WGPU_BACKEND=%2"
    set "WGPU_POWER_PREF=%3"
    set "WGPU_ADAPTER_NAME="
)
start "" /wait "%client%" --gpu-test
>> "%report%" echo Exitcode %ERRORLEVEL%
if exist "%LOCALAPPDATA%\Sivryn\gpu-test.log" type "%LOCALAPPDATA%\Sivryn\gpu-test.log" >> "%report%"
if exist "%LOCALAPPDATA%\Sivryn\crash.log" type "%LOCALAPPDATA%\Sivryn\crash.log" >> "%report%"
endlocal
exit /b 0
