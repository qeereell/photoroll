param(
    [string]$OutputDirectory = 'artifacts/desktop/Photo Roll',
    [string]$Executable = 'target/release/photobase-desktop.exe'
)
$ErrorActionPreference = 'Stop'
$projectDirectory = Split-Path -Parent $PSScriptRoot
$output = [IO.Path]::GetFullPath((Join-Path $projectDirectory $OutputDirectory))
$version = (Get-Content -Raw -LiteralPath (Join-Path $projectDirectory 'src-tauri/tauri.conf.json') | ConvertFrom-Json).version
$compiledPath = if ([IO.Path]::IsPathRooted($Executable)) { $Executable } else { Join-Path $projectDirectory $Executable }
$compiled = Get-Item -LiteralPath $compiledPath
if ($compiled.VersionInfo.FileVersion -ne $version) { throw 'Photo Roll.exe version does not match tauri.conf.json' }
New-Item -ItemType Directory -Force $output | Out-Null
& (Join-Path $PSScriptRoot 'prepare_face_assets.ps1') -Destination (Join-Path $OutputDirectory 'face-assets')
Copy-Item -LiteralPath $compiled.FullName -Destination (Join-Path $output 'Photo Roll.exe') -Force

# These are the exact filenames shipped by the previous fallback package.
function Remove-LegacyVideoFiles([string]$Directory) {
    $legacy = Get-Item -LiteralPath (Join-Path $Directory 'video-codec') -Force -ErrorAction SilentlyContinue
    if (-not $legacy) { return }
    if (-not $legacy.PSIsContainer -or ($legacy.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "Unexpected path at $($legacy.FullName)"
    }
    $names = @('ffmpeg.exe', 'LICENSE-FFmpeg-LGPL-3.0.txt', 'SOURCE.txt', 'avcodec-62.dll',
        'avdevice-62.dll', 'avfilter-11.dll', 'avformat-62.dll', 'avutil-60.dll', 'swresample-6.dll', 'swscale-9.dll')
    foreach ($name in $names) {
        $file = Get-Item -LiteralPath (Join-Path $legacy.FullName $name) -Force -ErrorAction SilentlyContinue
        if ($file -and -not $file.PSIsContainer -and -not ($file.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            Remove-Item -LiteralPath $file.FullName
        }
    }
    if (@(Get-ChildItem -LiteralPath $legacy.FullName -Force).Count -eq 0) {
        Remove-Item -LiteralPath $legacy.FullName
    }
}
Remove-LegacyVideoFiles $output
if (Test-Path -LiteralPath (Join-Path $output 'video-codec')) {
    throw 'The portable output contains other files in video-codec. Use a clean output directory.'
}
$nativeSource = Join-Path $projectDirectory 'assets/video-native'
$nativeOutput = Join-Path $output 'video-native'
$nativeFiles = @('libmpv-2.dll', 'COPYRIGHT-mpv.txt', 'LICENSE-mpv-LGPL-2.1.txt',
    'LICENSE-FFmpeg-LGPL-3.0.txt', 'LICENSE-FFmpeg-GPL-3.0.txt', 'SOURCE.txt')
$mpv = Join-Path $nativeSource 'libmpv-2.dll'
if ((Get-FileHash -LiteralPath $mpv -Algorithm SHA256).Hash -ne
    '25d731c8be2539b2400207d3fa872fd5a36b4d5e9aa930cd2282de1f9c9e16b1') {
    throw 'Unexpected libmpv binary for the Photo Roll distribution.'
}
New-Item -ItemType Directory -Force $nativeOutput | Out-Null
foreach ($name in $nativeFiles) {
    Copy-Item -LiteralPath (Join-Path $nativeSource $name) -Destination $nativeOutput -Force
}
$placesOutput = Join-Path $output 'places'
New-Item -ItemType Directory -Force $placesOutput | Out-Null
foreach ($placeFile in @('geonames.sqlite','manifest.json','LICENSE-GeoNames.txt')) {
    Copy-Item -LiteralPath (Join-Path $projectDirectory "assets/places/$placeFile") -Destination $placesOutput -Force
}
Copy-Item -LiteralPath (Join-Path $projectDirectory 'src/assets/fonts/manrope-OFL.txt') -Destination (Join-Path $output 'LICENSE-Manrope.txt') -Force
@'
Photo Roll — фотографии и видео

Запуск: Photo Roll.exe. Папки face-assets, video-native, places и DLL рядом с приложением должны сохранять своё расположение.
Настройки → Помощь → Нашли ошибку? открывает черновик письма. Здесь же можно скопировать адрес и шаблон для веб-почты или открыть Telegram.
Портреты: раскройте стопку похожих снимков и выберите «Связать версии портрета». В просмотрщике можно переключать версии, выбирать вариант для ленты и разъединять файлы через сведения о фотографии.
Настройки → Обновления: нажмите «Проверить обновления», чтобы увидеть версию, дату и описание последнего стабильного выпуска. Если выпуск поддерживает установку из программы, нажмите «Установить обновление и перезапустить». Photo Roll скачает полный комплект и перезапустится после проверки. Страница на GitHub доступна отдельной кнопкой.
Настройки → Оформление → Акцент: любой HEX/RGB, палитра, градиент и угол.
«Применить акцент» сохраняет выбор. «Отменить правку» возвращает сохранённый вариант.
Для сброса выберите «Стандартный синий», затем «Применить акцент». Закрытие отменяет несохранённое.
Сканирование → выберите папки → Миниатюры и EXIF / Сканирование лиц / Объекты и сцены / Полное сканирование.
После анализа объектов и сцен в общей ленте можно искать по словам «собака», «кошка», «дерево», «небо».
Пауза/продолжение/остановка доступны в очереди и внизу меню. Полный режим продолжает лица после ошибок отдельных файлов; итог с ошибками обозначен как частичный.
После закрытия запустите анализ снова: готовые результаты используются автоматически.
Модели загружаются только при необходимости нового анализа. Python и OpenCV не требуются.
Раздел «Люди»: неизвестные лица, ручные имена, предложения для подтверждения, портреты и исправление групп.
«Другой человек» открывает выбор, создание нового или отказ без назначения. Отмена не меняет данные.
Подбор учитывает все актуальные подтверждения одной версии модели и до 64 отказов. Слабые совпадения открываются отдельно.
Ошибки детектора можно отметить как «Не лицо» и вернуть через вкладку «Не лица».
При обновлении базы версии 2 автоматически создаётся faces.sqlite.before-refinement-v2.sqlite. Старые сборки эту новую базу не открывают.
Автоматического назначения имён и объединения нет. При изменении геометрии старые решения доступны для сверки.
На Главной «В этот день» показывает снимки за тот же день 1, 3, 5, 10 и 15 лет назад. Нажмите на год, чтобы открыть фотографии. Учитываются только известные даты съёмки.
Лента сгруппирована по дате съёмки EXIF. Неизвестные даты показаны отдельно.
«Группировать похожие»: близкие кадры короткой серии занимают одну карточку. «+N похожих» — число дополнительных совпадающих кадров.
«Посмотреть похожие» раскрывает серию под рядом. Можно выбрать обложку, исключить кадр или разгруппировать серию.
Ручные решения сохраняются. Исключённые и разгруппированные кадры больше не объединяются автоматически; оригиналы не меняются.
Алгоритм использует готовые миниатюры и EXIF: не более 3 секунд между соседями и 10 секунд на серию одного дня, до 64 кадров.
Без достоверной даты или доступной миниатюры кадры остаются отдельно. Для подготовки используйте выбранные папки → «Миниатюры и EXIF».
Автовыбор обложки — простая оценка резкости и экспозиции, ошибки сходства возможны.
Фильтры находят скрытые кадры. Временная обложка выдачи не меняет постоянную; в раскрытии отмечены кадры вне фильтров.
Просмотр с ленты листает все подходящие оригиналы, из раскрытой серии — её полный состав.
Множественный выбор: нажмите «Выбрать», щёлкайте фотографии, Ctrl добавляет/снимает, Shift выбирает диапазон в текущей выдаче. В стопке выбирается обложка; раскройте её, чтобы отметить отдельные кадры или всю серию. Счётчик учитывает уникальные оригиналы. «Готово» снимает выбор.
На странице человека или события нажмите «Закрепить». На Главной перетащите элемент за рукоятку или поставьте на неё фокус и нажмите ← или →. Нажатие на рукоятку открывает «Раньше» и «Позже».
События: создавайте именованные события из выбранных фотографий. В разделе «События» можно менять название, обложку и состав. Удаление события не удаляет фотографии.
При обновлении схемы 3 создаётся catalog.sqlite.before-stacks-v3.sqlite; старую программу поверх схемы 4 не открывать.
Период / Люди / Место / Камера применяются вместе. Несколько людей — вместе на одном фото.
Место — ближайший населённый пункт в пределах 100 км; справочник GeoNames, CC BY 4.0, geonames.org.
Папка places рядом с EXE содержит обязательный локальный справочник и лицензию.
Раздел «Места» показывает внизу фото с координатами в видимой области карты. Фильтры действуют вместе.
Обзорная карта включает города, реки и озёра. Данные Natural Earth из тега v5.1.2, общественное достояние: https://www.naturalearthdata.com/about/terms-of-use/
Подробная локальная карта Санкт-Петербурга и окрестностей основана на данных © OpenStreetMap contributors (ODbL 1.0, https://www.openstreetmap.org/copyright и https://opendatacommons.org/licenses/odbl/1-0/). Исходные запросы и подготовка набора описаны в docs/places-implementation.md проекта.
Подложка улиц OpenStreetMap включается отдельно. При включении поставщику видна область карты в виде номеров тайлов.
В «Местах» подробная карта рядом с видимыми GPS-снимками скачивается автоматически и доступна без сети после загрузки. Установленные карты занимают отдельное место на диске. Автозагрузку можно отключить в «Места → Офлайн-карты». Там же доступны ручная загрузка, размер и папка хранения. Региональные данные © OpenStreetMap contributors и VersaTiles (Shortbread, ODbL 1.0, https://download.versatiles.org/).
Видео: MP4, MOV, M4V, MKV из подключённых папок; для существующих источников нажмите «Обновить видео» в разделе «Видео».
Ролики хранятся в отдельном каталоге и не участвуют в анализе фотографий, лиц, стопок и Smart-папок.
Доступны даты из метаданных, постеры, длительность, размер, фильтры, избранное и встроенный плеер.
Если WebView2 не воспроизводит ролик, Photo Roll пробует открыть оригинал через libmpv. Если встроенный просмотр недоступен, выберите «Открыть в системе». Эта команда также доступна в меню плеера.
Пробел — пауза, стрелки — 5 секунд. Для полного экрана используйте кнопку на контрастной панели.
Неизвестные метаданные не заменяются датами файлов. Постеры берутся из Windows Shell, Media Foundation или libmpv.
Лицензии libmpv и встроенных библиотек FFmpeg, сведения об исходниках и сборке находятся в video-native.
Для уже обработанного видео без постера обновите подключённые папки в разделе «Видео». Photo Roll повторит попытку получить кадр при сканировании; результат зависит от установленных системных декодеров.
В разделе «Альбомы» доступны ручные подборки фотографий с обложкой.
В разделе «Дубль» нажмите «Сканировать дубликаты», чтобы найти точные копии среди фотографий из подключённых папок. Поиск можно отменить.
«Сравнить две копии» показывает снимки рядом. Выберите, какой из них оставить. Вторая копия покинет исходную папку только после подтверждения отправки в корзину Windows. Место на диске может освободиться после очистки корзины.
Чтобы вернуть копию в Photo Roll, восстановите её из корзины Windows и пересканируйте соответствующую подключённую папку.
Фотографии, видео и результаты остаются локальными.

Требования системы: Windows 10/11 x64 и Microsoft Edge WebView2 Runtime.
WebView2 — системная зависимость Tauri; эта переносная сборка не включает его установщик.
VC runtime включён рядом с EXE. Лицензии моделей и ONNX Runtime — в face-assets; VC — в LICENSE-vc-runtime.txt.
Это переносимая версия. Распакуйте весь ZIP в одну папку.
Переход с 0.2.0: закройте Photo Roll, распакуйте ZIP 0.2.1 в новую папку и запустите Photo Roll.exe оттуда.
Стандартная медиатека откроется под той же учётной записью Windows. При запуске с --data-dir укажите прежнюю папку медиатеки абсолютным путём.
'@ | Set-Content -LiteralPath (Join-Path $output 'README.txt') -Encoding utf8
Get-Content -Raw -LiteralPath (Join-Path $projectDirectory 'src/assets/leaflet-LICENSE.txt') |
    Add-Content -LiteralPath (Join-Path $output 'README.txt') -Encoding utf8
Get-Content -Raw -LiteralPath (Join-Path $projectDirectory 'src/assets/offline-map-LICENSES.txt') |
    Add-Content -LiteralPath (Join-Path $output 'README.txt') -Encoding utf8
'TinyCLIP (model in Photo Roll.exe), Microsoft Corporation. Vision-only INT8 ONNX export from onnx-community, revision 9463a9c508a344c837ffefe9d724f3827bf2dc79.' |
    Add-Content -LiteralPath (Join-Path $output 'README.txt') -Encoding utf8
Get-Content -Raw -LiteralPath (Join-Path $projectDirectory 'assets/object-model/LICENSE-TinyCLIP.txt') |
    Add-Content -LiteralPath (Join-Path $output 'README.txt') -Encoding utf8
$rawFiles = @(Get-ChildItem -LiteralPath $output -Recurse -File | Where-Object Name -ne 'distribution-manifest.json')
$files = @($rawFiles | ForEach-Object { [PSCustomObject]@{path=$_.FullName.Substring($output.Length).TrimStart([char]92);bytes=$_.Length;sha256=(Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash.ToLowerInvariant()} })
$totalBytes = [long](($rawFiles | Measure-Object -Property Length -Sum).Sum)
@{version=$version;created=(Get-Date).ToUniversalTime().ToString('o');files=$files;total_bytes=$totalBytes} | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath (Join-Path $output 'distribution-manifest.json') -Encoding utf8
Compress-Archive -LiteralPath $output -DestinationPath ($output+'.zip') -Force

# Update the launch path without closing an existing user window. Identical
# loaded DLLs/models need no write. Windows permits renaming a mapped EXE;
# preserve that previous image and restore the launch path if publication fails.
function Copy-RootDependency([string]$Source, [string]$Destination) {
    if ((Test-Path -LiteralPath $Destination) -and
        (Get-FileHash -LiteralPath $Source -Algorithm SHA256).Hash -eq
        (Get-FileHash -LiteralPath $Destination -Algorithm SHA256).Hash) { return }
    Copy-Item -LiteralPath $Source -Destination $Destination -Force
}
$rootExecutable = Join-Path $projectDirectory 'Photo Roll.exe'
try {
    Copy-RootDependency (Join-Path $output 'Photo Roll.exe') $rootExecutable
} catch {
    if (-not (Test-Path -LiteralPath $rootExecutable)) { throw }
    $previousDirectory = Join-Path $projectDirectory ('artifacts/desktop/previous-root/' + (Get-Date -Format 'yyyyMMdd-HHmmss-fff'))
    New-Item -ItemType Directory -Force $previousDirectory | Out-Null
    $previousExecutable = Join-Path $previousDirectory 'Photo Roll.exe'
    Move-Item -LiteralPath $rootExecutable -Destination $previousExecutable
    try { Copy-Item -LiteralPath (Join-Path $output 'Photo Roll.exe') -Destination $rootExecutable -Force }
    catch { Move-Item -LiteralPath $previousExecutable -Destination $rootExecutable; throw }
    Write-Output "Previous running image preserved: $previousExecutable"
}
$rootFaceAssets = Join-Path $projectDirectory 'face-assets'
New-Item -ItemType Directory -Force $rootFaceAssets | Out-Null
Get-ChildItem -LiteralPath (Join-Path $output 'face-assets') -File | ForEach-Object { Copy-RootDependency $_.FullName (Join-Path $rootFaceAssets $_.Name) }
Get-ChildItem -LiteralPath $output -Filter 'LICENSE*.txt' -File | ForEach-Object { Copy-RootDependency $_.FullName (Join-Path $projectDirectory $_.Name) }
$rootPlaces = Join-Path $projectDirectory 'places'
New-Item -ItemType Directory -Force $rootPlaces | Out-Null
Get-ChildItem -LiteralPath $placesOutput -File | ForEach-Object { Copy-RootDependency $_.FullName (Join-Path $rootPlaces $_.Name) }
Get-ChildItem -LiteralPath $output -Filter '*.dll' | ForEach-Object {
    Copy-RootDependency $_.FullName (Join-Path $projectDirectory $_.Name)
}
$rootNative = Join-Path $projectDirectory 'video-native'
New-Item -ItemType Directory -Force $rootNative | Out-Null
foreach ($name in $nativeFiles) {
    Copy-RootDependency (Join-Path $nativeOutput $name) (Join-Path $rootNative $name)
}
Remove-LegacyVideoFiles $projectDirectory
foreach ($name in @('README.txt', 'distribution-manifest.json')) {
    Copy-RootDependency (Join-Path $output $name) (Join-Path $projectDirectory $name)
}

$releaseAssets = Join-Path (Split-Path -Parent $output) "v$version"
New-Item -ItemType Directory -Force $releaseAssets | Out-Null
$zipName = "Photo-Roll-$version-windows-x64.zip"
Copy-Item -LiteralPath ($output+'.zip') -Destination (Join-Path $releaseAssets $zipName) -Force
Copy-Item -LiteralPath (Join-Path $output 'distribution-manifest.json') -Destination $releaseAssets -Force
$zipHash = (Get-FileHash -LiteralPath (Join-Path $releaseAssets $zipName)).Hash.ToLowerInvariant()
"$zipHash  $zipName" | Set-Content -LiteralPath (Join-Path $releaseAssets 'SHA256SUMS.txt') -Encoding ascii

Write-Output "Portable application: $output"
Write-Output "Root application: $(Join-Path $projectDirectory 'Photo Roll.exe')"
Write-Output "Local release assets: $releaseAssets"
