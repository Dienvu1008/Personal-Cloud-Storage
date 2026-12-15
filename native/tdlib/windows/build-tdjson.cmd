@echo off
call "C:\Program Files\Microsoft Visual Studio\18\Community\VC\Auxiliary\Build\vcvars64.bat" >nul || exit /b 1
set VCPKG_DISABLE_METRICS=1
cmake --build D:\dev\td-build --target tdjson -j 6
exit /b %ERRORLEVEL%
