#define DEFINE_OP(n) int op_##n(int x) { return helper_##n(x); }
#define GUARD(v) do { if (check_ready()) return (v); } while (0)
#define NAME_OF(x) #x
