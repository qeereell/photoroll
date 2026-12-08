# Photo Roll

Photo Roll — локальная фототека для Windows. Приложение помогает просматривать фото и видео, фильтровать снимки по датам, людям, местам и камерам, создавать альбомы и события и находить точные копии.

## Выпуски

Переносимые сборки для Windows и списки изменений публикуются в [GitHub Releases](https://github.com/qeereell/photoroll/releases).

В Photo Roll откройте «Настройки → Обновления» и нажмите «Проверить обновления», чтобы увидеть доступную версию и её список изменений.

Первый выпуск — [Photo Roll v0.1.1](https://github.com/qeereell/photoroll/releases/tag/v0.1.1).

## Сборка из исходников

Для Windows x64 нужны Node.js, Rust с инструментами MSVC и Visual Studio Build Tools с C++. Для запуска нужен WebView2 Runtime.

```powershell
npm ci
./scripts/npm.ps1 run build
./scripts/cargo.ps1 -CargoArguments @('build','--release','-p','photobase-desktop')
```

Сборка создаёт `target/release/photobase-desktop.exe`. Для полного переносимого комплекта используйте ZIP из релиза. Комплект включает модели, таблицу GeoNames и FFmpeg с файлами лицензий. Для локальной упаковки скопируйте папки `places` и `video-codec` из переносимого комплекта в `assets/` и запустите `scripts/package_desktop.ps1`. Тестовые медиатеки и локальные артефакты проверок хранятся вне этого репозитория.
