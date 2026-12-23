@echo off
rem Builds phone-kit.asi with MSVC (x64). Output: plugin\out\phone-kit.asi
setlocal
set "HERE=%~dp0"
if defined VCINSTALLDIR goto build
set "VSWHERE=%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe"
for /f "usebackq delims=" %%i in (`"%VSWHERE%" -latest -products * -property installationPath`) do set "VS=%%i"
call "%VS%\VC\Auxiliary\Build\vcvars64.bat" >nul || exit /b 1
:build
if not exist "%HERE%out" mkdir "%HERE%out"
cl /nologo /O2 /W4 /WX /std:c11 /MT /LD /D_CRT_SECURE_NO_WARNINGS ^
  /I "%HERE%third_party\vise-sdk\include" ^
  "%HERE%src\phone_kit.c" ^
  /Fo"%HERE%out\\" /Fe"%HERE%out\phone-kit.asi" ^
  /link /DLL kernel32.lib user32.lib || exit /b 1
del "%HERE%out\phone-kit.exp" "%HERE%out\phone-kit.lib" "%HERE%out\phone_kit.obj" 2>nul
echo built %HERE%out\phone-kit.asi
