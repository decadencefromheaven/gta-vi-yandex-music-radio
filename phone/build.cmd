@echo off
setlocal
set "HERE=%~dp0"
cl /nologo /O2 /W4 /MT /LD /I "%HERE%..\third-party\phone-kit\plugin\third_party\vise-sdk\include" "%HERE%phone-tune.c" /Fo"%HERE%phone-tune.obj" /Fe"%HERE%phone-tune.asi" /link /DLL kernel32.lib user32.lib
exit /b %errorlevel%
