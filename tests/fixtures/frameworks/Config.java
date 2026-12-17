class Config {
  @Bean
  public Object thing() { return null; }
  @Override
  protected boolean isHandler(Object x) { return false; }
  @Deprecated
  void unusedOld() {}
}
@ConfigurationProperties
class Props {
  public void setLocations(String s) {}
  static class Inner { public void setDepth(int d) {} }
}
