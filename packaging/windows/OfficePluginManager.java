/* Adapted from kkFileView v5.0.3, Apache-2.0. Windows workbench isolation:
 * honor Spring's configured office.home and never kill unrelated Office processes. */
package cn.keking.service;

import jakarta.annotation.PostConstruct;
import jakarta.annotation.PreDestroy;
import java.io.File;
import java.util.Arrays;
import org.jodconverter.core.office.InstalledOfficeManagerHolder;
import org.jodconverter.core.office.OfficeException;
import org.jodconverter.core.office.OfficeUtils;
import org.jodconverter.local.office.ExistingProcessAction;
import org.jodconverter.local.office.LocalOfficeManager;
import org.springframework.beans.factory.annotation.Value;
import org.springframework.boot.convert.DurationStyle;
import org.springframework.core.Ordered;
import org.springframework.core.annotation.Order;
import org.springframework.stereotype.Component;

@Component
@Order(Ordered.HIGHEST_PRECEDENCE)
public class OfficePluginManager {
    private LocalOfficeManager officeManager;
    @Value("${office.home}") private String officeHome;
    @Value("${office.plugin.server.ports:2001,2002}") private String serverPorts;
    @Value("${office.plugin.task.timeout:5m}") private String timeout;
    @Value("${office.plugin.task.taskexecutiontimeout:5m}") private String taskTimeout;
    @Value("${office.plugin.task.maxtasksperprocess:5}") private int maxTasks;

    @PostConstruct
    public void startOfficeManager() throws OfficeException {
        File home = new File(officeHome);
        if (!home.isAbsolute() || !new File(home, "program/soffice.exe").isFile()) {
            throw new IllegalStateException("Bundled LibreOffice directory is invalid");
        }
        int[] ports = Arrays.stream(serverPorts.split(",")).mapToInt(Integer::parseInt).toArray();
        officeManager = LocalOfficeManager.builder()
            .officeHome(home).portNumbers(ports)
            .workingDir(new File(System.getProperty("java.io.tmpdir")))
            .existingProcessAction(ExistingProcessAction.FAIL)
            .processTimeout(DurationStyle.detectAndParse(timeout).toMillis())
            .taskExecutionTimeout(DurationStyle.detectAndParse(taskTimeout).toMillis())
            .maxTasksPerProcess(maxTasks).build();
        officeManager.start();
        InstalledOfficeManagerHolder.setInstance(officeManager);
    }

    @PreDestroy
    public void destroyOfficeManager() {
        if (officeManager != null) OfficeUtils.stopQuietly(officeManager);
    }
}
