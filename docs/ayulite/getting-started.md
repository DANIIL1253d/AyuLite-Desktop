# Подготовка исходников

GitHub-репозиторий содержит патч к AyuGram 7.2.9, значок и проверку очистки кэша. Полная исходная база загружается отдельно из репозитория AyuGram. Windows x64 Release 7.2.9.0 собран и проверен тремя запусками с пустыми профилями; публикация бинарных релизов в GitHub ещё не настроена.

В PowerShell, из пустого рабочего каталога:

```powershell
git clone https://github.com/DANIIL1253d/AyuLite-Desktop.git
git clone --branch v7.2.9 --single-branch https://github.com/AyuGram/AyuGramDesktop.git AyuLite-Source
Set-Location AyuLite-Source
git checkout d4b7546e77f93ac4c9bb53a3fcf7e9ffbbecf1b5
git apply --check ../AyuLite-Desktop/patches/ayulite-7.2.9.patch
git apply ../AyuLite-Desktop/patches/ayulite-7.2.9.patch
New-Item -ItemType Directory -Force tools/ayulite | Out-Null
Copy-Item ../AyuLite-Desktop/tools/ayulite/cache_lifetime_probe.py tools/ayulite/
```

Если любая команда завершилась с ошибкой, остановитесь и устраните её перед следующей командой. Патч рассчитан на указанный коммит и проверен через `git apply --check` на неизменённой исходной базе.

Для изолированной проверки нужны Python 3 и компилятор MSVC. Откройте x64 Native Tools Command Prompt for Visual Studio в каталоге `AyuLite-Source` и запустите:

```text
python tools/ayulite/cache_lifetime_probe.py
```

Ожидаемый результат: восемь строк `PASS` и код завершения 0. Qt и подмодули для этой проверки не нужны. Она проверяет только логику очистки кэша, включая повторное кэширование при удалении сообщения из альбома.

## Сборка Windows x64

Нужны MSVC v143 14.44, Windows SDK 10.0.26100.0, Python 3.12, CMake 3.31 и Ninja. Для полного выполнения штатного скрипта подготовки установите также ATL и MFC из компонентов Visual Studio. Подробный список есть в `docs/building-win.md` загруженной базы.

Откройте x64 Native Tools Command Prompt for Visual Studio в каталоге `AyuLite-Source`. Используйте короткий путь к исходникам: глубоко вложенные каталоги могут превысить ограничения Windows.

```bat
set Platform=x64
set CMAKE_BUILD_PARALLEL_LEVEL=2
set NUMBER_OF_PROCESSORS=2
git submodule update --init --recursive
python Telegram/build/prepare/prepare.py silent
python Telegram/configure.py -G "Ninja Multi-Config" -DCMAKE_CONFIGURATION_TYPES=Release -DDESKTOP_APP_SPECIAL_TARGET=win64 -DDESKTOP_APP_ENABLE_LTO=OFF -DDESKTOP_APP_DISABLE_AUTOUPDATE=ON -DCMAKE_MSVC_DEBUG_INFORMATION_FORMAT= -DCMAKE_EXE_LINKER_FLAGS=/OPT:NOICF -DTDESKTOP_API_ID=2040 -DTDESKTOP_API_HASH=b18441a1ff607e10a989891a5462e627
cmake --build out --config Release --target Telegram --parallel 2
```

В команде указаны открытые параметры API из документации AyuGram. Для собственной публикации настройте параметры своего приложения Telegram.

Выходной файл — `out/Release/AyuLite.exe`. Имя цели CMake остаётся `Telegram`. Автообновления по умолчанию отключены: у AyuLite пока нет собственного канала обновлений. `NuGet.Config` задаёт официальный источник пакета WebView2 только для этого проекта.

Эта команда включает оптимизацию `/O2`, отключает LTO и отладочные символы. При LTO на машине с 16 ГБ RAM линковщик выделял больше 17 ГБ и почти всё время ожидал подкачку. Для сборки с символами уберите параметр `CMAKE_MSVC_DEBUG_INFORMATION_FORMAT`. Отсутствие PDB ограничивает разбор падений.

Для отдельной LTO-сборки на машине с большим запасом памяти задайте `-DDESKTOP_APP_ENABLE_LTO=ON` и `"-DCMAKE_EXE_LINKER_FLAGS=/OPT:NOICF /CGTHREADS:1"`. Её выигрыш в скорости и памяти клиента ещё не измерен.

[Область проверки и методика измерений](performance.md).
