/* Stands in for the Mac's steamclient library, so that the bridge can be tested
 * without Steam: a few calls, with answers the test knows. */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define API __attribute__((visibility("default")))
typedef void *fn;

static int pipe_opened, user = 7;

static uint32_t app_id(void *self) { const char *s = getenv("SteamAppId"); return s ? atoi(s) : 0; }
static const char *country(void *self) { return "SE"; }
static uint64_t steam_id(void *self) { return 76561197960287930ull; }
static int same_user(void *self) { return user; }
static char yes(void *self) { return 1; }
static void nothing(void *self) { fprintf(stderr, "stand-in: a call it does not know\n"); }

static fn utils_calls[64], user_calls[64], client_calls[64];
static fn *utils = utils_calls, *user_object = user_calls, *client = client_calls;

static int create_pipe(void *self) { pipe_opened = 1; return 3; }
static char release_pipe(void *self, int pipe) { return pipe == 3; }
static int connect_user(void *self, int pipe)
{
    return pipe == 3 && !getenv("NOBODY_SIGNED_IN") ? user : 0;
}
static void release_user(void *self, int pipe, int u) {}
static void *get_utils(void *self, int pipe, const char *version) { return pipe == 3 ? &utils : 0; }
static void *get_user(void *self, int u, int pipe, const char *version) { return u == user ? &user_object : 0; }

API void *CreateInterface(const char *name, int *result)
{
    for (int i = 0; i < 64; i++) utils_calls[i] = user_calls[i] = client_calls[i] = nothing;
    client_calls[0] = create_pipe;
    client_calls[1] = release_pipe;
    client_calls[2] = connect_user;
    client_calls[4] = release_user;
    client_calls[5] = get_user;
    client_calls[9] = get_utils;
    utils_calls[4] = country;
    utils_calls[9] = app_id;
    user_calls[0] = same_user;
    user_calls[1] = yes;
    user_calls[2] = steam_id;
    if (result) *result = 0;
    return strncmp(name, "SteamClient", 11) ? 0 : &client;
}

/* A mod was downloaded, and then: nothing more. Windows leaves four bytes more
 * space in two places. */
struct message { int32_t user, id; uint8_t *data; int32_t size; };
#pragma pack(push, 4)
struct downloaded { int32_t result; uint64_t file; uint32_t app; int32_t size; char name[260]; uint64_t owner; }
    answer = { 1, 123456789012ull, 620, 5, "mod.zip", 76561197960287930ull };
#pragma pack(pop)
static int sent;

API char Steam_BGetCallback(int pipe, struct message *m, int *ignored)
{
    if (sent++) return 0;
    m->user = user; m->id = 1317; m->data = (uint8_t *)&answer; m->size = sizeof answer;
    return 1;
}
API void Steam_FreeLastCallback(int pipe) {}
API char Steam_GetAPICallResult(int pipe, uint64_t call, void *out, int size, int id, char *failed) { return 0; }
API void Steam_ReleaseThreadLocalMemory(int exiting) {}
