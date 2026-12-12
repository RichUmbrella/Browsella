// SPDX-License-Identifier: GPL-3.0-or-later
// Optional process so a missing or older Plasma stack never prevents startup.
#include <KApplicationTrader>
#include <KService>
#include <QCoreApplication>
#include <cstdio>

int main(int argc, char **argv)
{
    QCoreApplication app(argc, argv);
    const auto args = app.arguments();
    if (args.size() != 2 || (args[1] != "--get" && args[1] != "--set")) return 2;

    const auto id = QStringLiteral("browsella.desktop");
    const QStringList schemes{QStringLiteral("x-scheme-handler/http"),
                              QStringLiteral("x-scheme-handler/https")};
    if (args[1] == "--set") {
        const auto browser = KService::serviceByStorageId(id);
        if (!browser || !browser->isApplication() || browser->exec().isEmpty()) return 3;
        for (const auto &type : schemes) KApplicationTrader::setPreferredService(type, browser);
        return 0;
    }
    // Query in a fresh process after KSyCoca has been rebuilt.
    for (const auto &type : schemes) {
        const auto service = KApplicationTrader::preferredService(type);
        std::puts(service ? service->storageId().toUtf8().constData() : "-");
    }
}
