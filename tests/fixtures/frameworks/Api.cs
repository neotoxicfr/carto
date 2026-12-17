public class Api {
    [HttpGet]
    public int GetItems() { return 0; }
    [Obsolete]
    public void UnusedLegacy() {}
}
