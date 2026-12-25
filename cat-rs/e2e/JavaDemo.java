import com.dianping.cat.Cat;
import com.dianping.cat.message.Message;
import com.dianping.cat.message.Transaction;
import java.util.*;

/** 用真实的 Java 客户端发送固定的数据。参数：应用名。 */
public class JavaDemo {
    public static void main(String[] args) throws Exception {
        Cat.initializeByDomain(args[0], 2280, 8080, "127.0.0.1");
        Thread.sleep(500);
        Transaction url = Cat.newTransaction("URL", "/order/12345/pay");
        Cat.logEvent("URL.Server", "10.0.0.9", Message.SUCCESS, "中文=订单&k=v\tTAB\nNL");
        Transaction call = Cat.newTransaction("Call", "stock:deduct");
        call.setStatus(new IllegalStateException("x"));
        call.complete();
        Cat.logError("pay failed", new RuntimeException("boom"));
        Map<String, String> tags = new LinkedHashMap<>();
        tags.put("city", "台北");
        tags.put("ch", "app");
        Cat.logMetricForCount("order.tag", 2, tags);
        Cat.logMetricForDuration("order.time", 25);
        System.out.println("MESSAGE_ID " + Cat.getCurrentMessageId());
        Thread.sleep(1100);
        url.setStatus(Message.SUCCESS);
        url.complete();
        for (int i = 0; i < 250; i++) {
            Transaction sql = Cat.newTransaction("SQL", "root.q" + (i % 2));
            sql.setStatus(i % 50 == 0 ? "ERR" : Message.SUCCESS);
            sql.complete();
        }
        for (int i = 0; i < 57; i++) Cat.logEvent("Biz", "standalone", i % 19 == 0 ? "FAIL" : "0", "");
        Transaction big = Cat.newTransaction("Task", "big");
        for (int i = 0; i < 2500; i++) Cat.logEvent("Loop", "e" + (i % 3));
        big.setStatus(Message.SUCCESS);
        big.complete();
        // 合并发送的小事务，最后一批要等约 30 秒。
        Thread.sleep(40_000);
        System.exit(0);
    }
}
