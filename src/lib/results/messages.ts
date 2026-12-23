type Labels = Record<string, [string, string]>;

const reasons: Labels = {
  manual_copy: ["Automatic paste unavailable", "Автовставка недоступна"],
  no_target: ["No text field at the start", "В начале записи поле не найдено"],
  focus_timeout: ["The field check timed out", "Поле не ответило вовремя"],
  focus_unavailable: ["Could not verify the original field", "Не удалось проверить исходное поле"],
  unsupported_field: ["No editable field found", "Поле для ввода недоступно"],
  password: ["Password field detected", "Выбрано поле пароля"],
  terminal_review: ["Check control characters", "Проверьте управляющие символы"],
  focus_changed: ["The original field lost focus", "Фокус перешёл в другое поле"],
  clipboard_busy: ["Another app is using the clipboard", "Буфер обмена занят другой программой"],
  clipboard_format: ["Cannot safely restore the clipboard format", "Нельзя восстановить формат буфера"],
  clipboard_changed: ["The clipboard changed or could not be verified", "Содержимое буфера изменилось или недоступно"],
  clipboard_unavailable: ["Clipboard unavailable", "Буфер обмена недоступен"],
  restore_failed: ["Could not restore the clipboard", "Не удалось восстановить буфер обмена"],
  input_failed: ["Could not send the paste command", "Не удалось отправить команду вставки"],
};

const warnings: Labels = {
  key: ["Editing failed because the key was rejected", "Правка недоступна из-за отклонённого ключа"],
  limit: ["Editing limit reached", "Исчерпан лимит на правку"],
  network: ["Connection lost during editing", "При правке прервалась связь"],
  timeout: ["Editing timed out", "Истекло время ожидания правки"],
  model: ["Editing model unavailable", "Модель для правки недоступна"],
  incomplete: ["Editing was incomplete", "Получена неполная правка"],
  other: ["Editing unavailable", "Правка недоступна"],
};

export function editingWarning(warning: string, ru: boolean) {
  return (warnings[warning] ?? warnings.other)[ru ? 1 : 0];
}

export function manualNotice(reason: string, ru: boolean) {
  const title = (reasons[reason] ?? reasons.manual_copy)[ru ? 1 : 0];
  if (reason === "password") {
    return {
      title,
      icon: "lock",
      help: ru ? "Автовставка в поля паролей отключена" : "Automatic paste is off in password fields",
    };
  }
  if (reason === "terminal_review") {
    return {
      title,
      icon: "warn",
      help: ru ? "Терминал может выполнить команду при вставке" : "Pasting may run a command in the terminal",
    };
  }
  if (reason === "restore_failed") {
    return {
      title,
      icon: "warn",
      help: ru ? "Проверьте поле и буфер перед копированием" : "Check the field and clipboard before copying again",
    };
  }
  if (reason.startsWith("clipboard_")) {
    return {
      title,
      icon: "warn",
      help: ru ? "Копирование заменит содержимое буфера" : "Copying replaces the clipboard contents",
    };
  }
  return {
    title,
    icon: reason === "manual_copy" ? "info" : "warn",
    help: ru ? "Скопируйте текст и вставьте в нужное поле" : "Copy and paste the text manually",
  };
}
