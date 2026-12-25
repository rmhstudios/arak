/* Through the bridge to a real Steam. Says how it went, and nothing about who
 * is signed in: the log is public. */
#include <windows.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#define M(object, index, type, ...) ((type (*)(__VA_ARGS__))(*(void ***)(object))[index])

struct message { int32_t user, id; uint8_t *data; int32_t size; };

static int bad;
static void check(const char *name, int ok)
{
    if (!ok) bad = 1;
    printf("%-7s %s\n", ok ? "ok" : "FAILED", name);
}

int main(void)
{
    char path[MAX_PATH] = "";
    DWORD size = sizeof path;
    setvbuf(stdout, NULL, _IONBF, 0);
    RegGetValueA(HKEY_CURRENT_USER, "Software\\Valve\\Steam\\ActiveProcess", "SteamClientDll64", RRF_RT_REG_SZ, NULL, path, &size);
    HMODULE dll = LoadLibraryExA(path, NULL, LOAD_WITH_ALTERED_SEARCH_PATH);
    check("Steam's library loads", dll != NULL);
    if (!dll) return 1;
    void *(*create)(const char *, int *) = (void *)GetProcAddress(dll, "CreateInterface");
    char (*next)(int, struct message *, int *) = (void *)GetProcAddress(dll, "Steam_BGetCallback");
    void (*done)(int) = (void *)GetProcAddress(dll, "Steam_FreeLastCallback");
    void *client = create("SteamClient020", NULL);
    check("it has a client", client != NULL);
    if (!client) return 1;
    int pipe = M(client, 0, int, void *)(client);
    int user = pipe ? M(client, 2, int, void *, int)(client, pipe) : 0;
    check("Steam runs, with someone signed in", user != 0);
    if (!user) return 1;
    void *who = M(client, 5, void *, void *, int, int, const char *)(client, user, pipe, "SteamUser021");
    void *utils = M(client, 9, void *, void *, int, const char *)(client, pipe, "SteamUtils010");
    void *apps = M(client, 15, void *, void *, int, int, const char *)(client, user, pipe, "STEAMAPPS_INTERFACE_VERSION008");
    uint64_t id = 0;
    M(who, 2, uint64_t *, void *, uint64_t *)(who, &id);
    check("it is online", M(who, 1, char, void *)(who));
    check("the player is known", id >> 52 == 0x011);
    uint32_t app = M(utils, 9, uint32_t, void *)(utils);
    check("it takes this for the game", app == strtoul(getenv("SteamAppId"), NULL, 10));
    check("the player owns it", M(apps, 0, char, void *)(apps));

    /* What online games show their servers. The answer comes as a message. */
    char ticket[1024];
    uint32_t length = 0;
    int handle = M(who, 13, int, void *, void *, int, uint32_t *)(who, ticket, sizeof ticket, &length);
    int answer = 0;
    for (int i = 0; i < 300 && !answer; i++) {
        struct message m;
        while (next(pipe, &m, NULL)) {
            if (m.id == 163) answer = *(int32_t *)(m.data + 4); /* GetAuthSessionTicketResponse_t */
            done(pipe);
        }
        Sleep(50);
    }
    check("a ticket for online games", handle && length > 100 && answer == 1);
    if (handle && answer != 1) printf("note    Steam's answer about the ticket: %d\n", answer);
    return bad;
}
