@echo off
rem TDLib v1.8.71 Windows x64 build (tdjson.dll), session-only environment, no PATH changes.
call "C:\Program Files\Microsoft Visual Studio\18\Community\VC\Auxiliary\Build\vcvars64.bat" >nul || exit /b 1
set VCPKG_DISABLE_METRICS=1
cmake -S D:\dev\td -B D:\dev\td-build -G Ninja ^
  -DCMAKE_MAKE_PROGRAM="C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\Ninja\ninja.exe" ^
  -DCMAKE_BUILD_TYPE=Release ^
  -DCMAKE_TOOLCHAIN_FILE=D:/dev/vcpkg/scripts/buildsystems/vcpkg.cmake ^
  -DVCPKG_TARGET_TRIPLET=x64-windows-static-md ^
  -DGPERF_EXECUTABLE=D:/dev/vcpkg/installed/x64-windows/tools/gperf/gperf.exe
exit /b %ERRORLEVEL%
