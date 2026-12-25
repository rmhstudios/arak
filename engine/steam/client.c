/* steamclient.dll and steamclient64.dll for bottles without Steam. Games load
 * them; Wine then leads each function here to the one of lsteamclient (patch
 * 1004). It writes a jump over the first bytes, so each has room for one, and
 * they must not be merged. */
#define FUNCTION(name) \
    __declspec(dllexport) __attribute__((naked, aligned(32), no_icf)) void name(void) \
    { __asm__("xor %eax, %eax\n\tret\n\t.skip 16, 0xcc"); }

FUNCTION(Breakpad_SteamMiniDumpInit)
FUNCTION(Breakpad_SteamSetAppID)
FUNCTION(Breakpad_SteamSetSteamID)
FUNCTION(Breakpad_SteamWriteMiniDumpSetComment)
FUNCTION(Breakpad_SteamWriteMiniDumpUsingExceptionInfoWithBuildId)
FUNCTION(CreateInterface)
FUNCTION(Steam_BGetCallback)
FUNCTION(Steam_FreeLastCallback)
FUNCTION(Steam_GetAPICallResult)
FUNCTION(Steam_IsKnownInterface)
FUNCTION(Steam_NotifyMissingInterface)
FUNCTION(Steam_ReleaseThreadLocalMemory)

__attribute__((naked, aligned(32), no_icf)) void start(void)
{
#ifdef __i386__
    __asm__("mov $1, %eax\n\tret $12\n\t.skip 16, 0xcc");
#else
    __asm__("mov $1, %eax\n\tret\n\t.skip 16, 0xcc");
#endif
}
