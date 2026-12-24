import { useTranslation } from "react-i18next";
import { Platform } from "react-native";
import { SettingsActionRow } from "@/components/settings/SettingsRows";
import { Progress, ProgressFilledTrack } from "@/components/ui/progress";
import { Text } from "@/components/ui/text";
import { VStack } from "@/components/ui/vstack";
import {
  exportDownloads,
  useDownloadExport,
} from "@/services/offline/exportDownloads";
import { useCurrentAuthScope } from "@/stores/auth";

export default function ExportDownloadsRow({ count }: { count: number }) {
  const { t, i18n } = useTranslation();
  const scope = useCurrentAuthScope();
  const status = useDownloadExport();
  if (Platform.OS !== "android" || !scope) return null;
  const busy = status?.phase === "picking" || status?.phase === "copying";
  const current = status?.scope === scope ? status : null;
  // Crowdin owns ru.json. Keep the migration action usable until its first
  // sync; the translated resource wins as soon as it is present.
  const text = (
    key: string,
    ru: string,
    values?: Record<string, string | number>,
  ) =>
    t(`app.settings.offlineSettings.exportDownloads${key}`, {
      ...(i18n.language === "ru" && { fallbackLng: false, defaultValue: ru }),
      ...values,
    });

  return (
    <VStack>
      <SettingsActionRow
        label={text("Label", "Перенос скачанного в Rustio")}
        description={text(
          "Description",
          "Скопировать скачанные треки текущего аккаунта и сведения о них в общую папку. Оригиналы останутся в Wavio.",
        )}
        actionLabel={text("Action", "Экспорт")}
        onPress={() => void exportDownloads()}
        disabled={busy || count === 0}
      />
      {current?.phase === "copying" && (
        <VStack className="gap-y-2 pb-4">
          <Text className="text-primary-100 text-sm">
            {text(
              "Progress",
              "Обработано {{done}} из {{total}}. Оставьте Wavio открытым.",
              { done: current.done, total: current.total },
            )}
          </Text>
          <Progress
            value={Math.round((100 * current.done) / current.total)}
            className="bg-primary-600"
          >
            <ProgressFilledTrack className="bg-emerald-500" />
          </Progress>
        </VStack>
      )}
      {current?.phase === "complete" && (
        <Text
          className={
            current.copied === current.total
              ? "text-emerald-400 text-sm pb-4"
              : "text-orange-400 text-sm pb-4"
          }
        >
          {text(
            "Complete",
            "Скопировано {{copied}} из {{total}}. В Rustio выберите папку {{folder}}.",
            {
              copied: current.copied,
              total: current.total,
              folder: current.folder,
            },
          )}
        </Text>
      )}
      {current?.phase === "restricted" && (
        <Text className="text-orange-400 text-sm pb-4">
          {t("app.settings.offlineSettings.downloadLocationRestricted")}
        </Text>
      )}
      {current?.phase === "unsupported" && (
        <Text className="text-orange-400 text-sm pb-4">
          {t("app.settings.offlineSettings.downloadLocationUnsupported")}
        </Text>
      )}
      {current?.phase === "failed" && (
        <Text className="text-orange-400 text-sm pb-4">
          {text(
            "Failed",
            "Не удалось завершить экспорт. Проверьте свободное место и доступ к папке. Оригиналы сохранены.",
          )}
        </Text>
      )}
    </VStack>
  );
}
