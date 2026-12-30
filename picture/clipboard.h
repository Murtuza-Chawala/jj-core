// ---------------------------------------------------------------- the clipboard. A text is put there by a process of its own, this same file, and never by the picture: Windows keeps the piece of memory in which a text
// was handed over, in the process that did it, for as long as the text stands on the clipboard, and then gives it back as it is. Nobody but Windows may write to it, so a message that was clicked would still
// be in the memory of the picture after the messages were closed.
// The text goes through a pipe that only the new process has: a command line, and an environment too, can be read by others. A copied message is marked, and goes from the clipboard when the messages close (panoSaat in talk.h)
static const wchar_t* panoSozu() { return L"--to-clipboard"; }
static const DWORD PANO_SURE = 1000, PANO_EN_COK = 4 << 20; // the process is ended after so long, whatever holds it up; and more letters than any text here has
static GUID panoIzi{};                                       // of the message that was copied last, as long as it may stand there; zero: none
static UINT panoBicimi() { return RegisterClipboardFormatW(L"JJ message"); }
static bool panoYaz(HANDLE h, const void* p, DWORD n) {
  DWORD k = 0;
  return WriteFile(h, p, n, &k, nullptr) && k == n;
}
static bool panoyaKoy(const std::wstring& y, bool mesaj = false) { // false: it does not stand there
  const DWORD boy = (DWORD)(y.size() * sizeof(wchar_t));
  GUID iz{};
  HANDLE oku = nullptr, yaz = nullptr;
  if (y.empty() || y.size() > PANO_EN_COK || (mesaj && FAILED(CoCreateGuid(&iz))) || !CreatePipe(&oku, &yaz, nullptr, boy + 4096)) return false; // as large as the text: writing does not wait for the other side
  std::vector<std::wstring> k = resimKomutu();
  k.push_back(panoSozu());
  PROCESS_INFORMATION pi{};
  const bool acildi = surecAc(k, false, oku, nullptr, nullptr, 0, pi);
  CloseHandle(oku);
  const bool verildi = acildi && panoYaz(yaz, &iz, sizeof iz) && panoYaz(yaz, y.data(), boy); // straight from the place where it stands: there is no copy of it to wipe
  if (acildi && !verildi) TerminateProcess(pi.hProcess, 1);                                    // half a text does not go there
  CloseHandle(yaz);
  if (!acildi) {
    kayit("pano: baslatilamadi (hata %lu)", GetLastError());
    return false;
  }
  DWORD kod = 1;
  if (WaitForSingleObject(pi.hProcess, 5 * PANO_SURE) != WAIT_OBJECT_0) TerminateProcess(pi.hProcess, 1); // Windows can be slow to start it
  else GetExitCodeProcess(pi.hProcess, &kod);
  CloseHandle(pi.hThread);
  CloseHandle(pi.hProcess);
  if (!verildi || kod) {
    kayit("pano: olmadi, %lu", kod);
    return false;
  }
  panoIzi = iz;
  return true;
}
static bool panoBirak() { // the message goes from the clipboard if it is still the one that stands there, and nothing else does. false: another program holds the clipboard, or the computer is locked
  if (panoIzi == GUID{}) return true;
  if (!OpenClipboard(nullptr)) return false;
  bool bizim = false;
  if (const HANDLE b = GetClipboardData(panoBicimi())) { // only the mark: the text itself would come into this memory
    if (const void* p = GlobalSize(b) >= sizeof panoIzi ? GlobalLock(b) : nullptr) {
      bizim = !memcmp(p, &panoIzi, sizeof panoIzi);
      GlobalUnlock(b);
    }
  }
  const bool oldu = !bizim || EmptyClipboard();
  CloseClipboard();
  if (oldu) panoIzi = GUID{};
  return oldu;
}
// ---- the other side, before anything of the picture begins
static bool panoAnneBiz() { // started by this same file. By hand, or by another program, it does nothing
  auto yol = [](DWORD no) {
    std::wstring y(32768, 0);
    DWORD n = (DWORD)y.size();
    const HANDLE h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, no);
    if (!h || !QueryFullProcessImageNameW(h, 0, &y[0], &n)) n = 0;
    if (h) CloseHandle(h);
    y.resize(n);
    return y;
  };
  DWORD anne = 0;
  const HANDLE l = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
  PROCESSENTRY32W e{};
  e.dwSize = sizeof e;
  if (l == INVALID_HANDLE_VALUE) return false;
  for (BOOL v = Process32FirstW(l, &e); v && !anne; v = Process32NextW(l, &e))
    if (e.th32ProcessID == GetCurrentProcessId()) anne = e.th32ParentProcessID;
  CloseHandle(l);
  const std::wstring ben = yol(GetCurrentProcessId());
  return anne && !ben.empty() && !_wcsicmp(yol(anne).c_str(), ben.c_str());
}
static bool panoKoy(HWND h, UINT bicim, const void* p, size_t n) { // from here on it belongs to Windows
  const HGLOBAL b = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, n);
  if (!h || !b) return false;
  memcpy(GlobalLock(b), p, n);
  GlobalUnlock(b);
  return bicim && SetClipboardData(bicim, b);
}
static int panoIsi() { // -1: this process is not here for that. It takes one text, and ends: its memory goes with it
  int n = 0;
  LPWSTR* const a = CommandLineToArgvW(GetCommandLineW(), &n);
  const bool bu = a && n > 1 && !wcscmp(a[n - 1], panoSozu());
  LocalFree(a);
  if (!bu) return -1;
  const HANDLE gir = GetStdHandle(STD_INPUT_HANDLE);
  if (GetFileType(gir) != FILE_TYPE_PIPE || !panoAnneBiz()) return 2;
  std::thread([] {
    Sleep(PANO_SURE);
    TerminateProcess(GetCurrentProcess(), 3);
  }).detach();
  GUID iz{};
  std::string s;
  char t[4096];
  for (DWORD k = 0; ReadFile(gir, t, sizeof t, &k, nullptr) && k;) {
    s.append(t, k);
    if (s.size() > sizeof iz + PANO_EN_COK * sizeof(wchar_t)) return 1;
  }
  if (s.size() <= sizeof iz || s.size() % sizeof(wchar_t)) return 1;
  memcpy(&iz, s.data(), sizeof iz);
  s.append(sizeof(wchar_t), 0);
  const HWND h = CreateWindowExW(0, L"STATIC", L"", 0, 0, 0, 0, 0, HWND_MESSAGE, nullptr, nullptr, nullptr); // without a window of its own nothing can be put there
  for (int i = 0; !OpenClipboard(h); i++) { // another program holds it for a moment
    if (i == 5) return 1;
    Sleep(20);
  }
  bool oldu = EmptyClipboard() != 0;
  if (oldu && !(iz == GUID{})) { // a message: Windows keeps it out of the history of the clipboard and sends it to no other device (Microsoft, "Clipboard Formats"). Before the text: whoever watches the clipboard sees all of it at once
    const DWORD hayir = 0;
    for (const wchar_t* ad : {L"ExcludeClipboardContentFromMonitorProcessing", L"CanIncludeInClipboardHistory", L"CanUploadToCloudClipboard"}) oldu = oldu && panoKoy(h, RegisterClipboardFormatW(ad), &hayir, sizeof hayir);
    oldu = oldu && panoKoy(h, panoBicimi(), &iz, sizeof iz);
  }
  oldu = oldu && panoKoy(h, CF_UNICODETEXT, s.data() + sizeof iz, s.size() - sizeof iz);
  if (!oldu) EmptyClipboard(); // no message without its marks
  CloseClipboard();
  return oldu ? 0 : 1;
}
