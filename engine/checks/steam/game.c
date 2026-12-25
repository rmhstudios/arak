/* What a game's own Steam library does, against the stand-in's answers. */
#include <windows.h>
#include <stdint.h>
#include <stdio.h>
#ifdef __i386__
#define CALL __thiscall
#else
#define CALL
#endif
#define M(object, index, type, ...) ((type (CALL *)(__VA_ARGS__))(*(void ***)(object))[index])

static int bad;
#define CHECK(name, ok) do { int k = !!(ok); if (!k) bad = 1; printf("%s %s\n", k ? "ok" : "FAILED", name); } while (0)

struct message { int32_t user, id; uint8_t *data; int32_t size; };

int main(int argc, char **argv)
{
    setvbuf(stdout, NULL, _IONBF, 0);
    HMODULE dll = LoadLibraryExA(argv[1], NULL, LOAD_WITH_ALTERED_SEARCH_PATH);
    if (!dll) { printf("FAILED to load %s: %lu\n", argv[1], GetLastError()); return 1; }
    void *(__cdecl *create)(const char *, int *) = (void *)GetProcAddress(dll, "CreateInterface");
    char (__cdecl *next)(int, struct message *, int *) = (void *)GetProcAddress(dll, "Steam_BGetCallback");
    void (__cdecl *done)(int) = (void *)GetProcAddress(dll, "Steam_FreeLastCallback");
    DWORD pid = 0, size = 4;
    if (argc > 2) {
        RegGetValueA(HKEY_CURRENT_USER, "Software\\Valve\\Steam\\ActiveProcess", "pid", RRF_RT_REG_DWORD, NULL, &pid, &size);
        CHECK("Steam is running", WaitForSingleObject(OpenProcess(SYNCHRONIZE, FALSE, pid), 0) == WAIT_TIMEOUT);
        CHECK("Steam's window", FindWindowA("vguiPopupWindow", "Steam") != NULL);
        HANDLE ack = CreateEventA(NULL, FALSE, FALSE, "STEAM_START_ACK_EVENT1234");
        ReleaseSemaphore(OpenSemaphoreA(SEMAPHORE_ALL_ACCESS, FALSE, "STEAM_DIPC_CONSUME"), 1, NULL);
        CHECK("copy protection has its answer", WaitForSingleObject(ack, 5000) == WAIT_OBJECT_0);
    }
    CHECK("the bridge is loaded", GetModuleHandleA("lsteamclient.dll") != NULL);
    void *client = create("SteamClient020", NULL);
    CHECK("a client", client != NULL);
    if (!client) return 1;
    int pipe = M(client, 0, int, void *)(client);
    int user = M(client, 2, int, void *, int)(client, pipe);
    CHECK("a pipe and a user", pipe && user);
    void *utils = M(client, 9, void *, void *, int, const char *)(client, pipe, "SteamUtils010");
    void *who = M(client, 5, void *, void *, int, int, const char *)(client, user, pipe, "SteamUser021");
    CHECK("the app is the one asked for", M(utils, 9, uint32_t, void *)(utils) == 620);
    CHECK("text comes over", !strcmp(M(utils, 4, const char *, void *)(utils), "SE"));
    uint64_t id = 0;
    M(who, 2, uint64_t *, void *, uint64_t *)(who, &id);
    CHECK("the player", id == 76561197960287930ull);
    struct message m = {0};
    CHECK("a message", next(pipe, &m, NULL) && m.id == 1317 && m.user == user);
    CHECK("in Windows' layout", m.size == 296 && *(uint64_t *)(m.data + 8) == 123456789012ull
        && !strcmp((char *)m.data + 24, "mod.zip") && *(uint64_t *)(m.data + 288) == id);
    done(pipe);
    CHECK("and no more", !next(pipe, &m, NULL));
    /* The bridge caches what it hands out, so this is what a frame costs. */
    LARGE_INTEGER a, b, f;
    QueryPerformanceFrequency(&f);
    QueryPerformanceCounter(&a);
    for (int i = 0; i < 100000; i++) M(utils, 9, uint32_t, void *)(utils);
    QueryPerformanceCounter(&b);
    printf("one call takes %.0f ns\n", (b.QuadPart - a.QuadPart) * 1e9 / f.QuadPart / 100000);
    return bad;
}
