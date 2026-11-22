# Подготовка исходников

На этом этапе GitHub-репозиторий содержит патч к AyuGram 7.2.9, значок и проверку очистки кэша. Полная исходная база загружается отдельно из репозитория AyuGram. Готового исполняемого файла пока нет.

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

Для дальнейшей работы с полным клиентом потребуются подмодули и сторонние библиотеки. Исходные инструкции находятся в `docs/building-win.md` загруженной базы. Сборка клиента и измерение его памяти ещё не выполнены. [Область проверки и методика измерений](performance.md).
