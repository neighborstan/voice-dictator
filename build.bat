@echo off
setlocal EnableExtensions DisableDelayedExpansion
set "ERRORLEVEL="

echo [1/4] Loading MSVC environment...
call "%ProgramFiles(x86)%\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul
if not "%ERRORLEVEL%"=="0" (
    echo ERROR: Could not load the Visual Studio 2022 x64 build tools. 1>&2
    exit /b 1
)
set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"

pushd "%~dp0" || exit /b 1
node "scripts\build-portable.mjs"
set "BUILD_RESULT=%ERRORLEVEL%"
popd
exit /b %BUILD_RESULT%
