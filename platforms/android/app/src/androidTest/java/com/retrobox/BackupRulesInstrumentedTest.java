package com.retrobox;

import static org.junit.Assert.*;
import android.content.Context;
import android.content.pm.ApplicationInfo;
import android.content.res.XmlResourceParser;
import androidx.test.ext.junit.runners.AndroidJUnit4;
import androidx.test.platform.app.InstrumentationRegistry;
import java.util.Arrays;
import java.util.HashSet;
import java.util.Set;
import org.junit.Test;
import org.junit.runner.RunWith;

@RunWith(AndroidJUnit4.class)
public class BackupRulesInstrumentedTest {
    @Test public void privateDataExcludedFromBackupAndTransfer() throws Exception {
        Context context = InstrumentationRegistry.getInstrumentation().getTargetContext();
        assertEquals(0, context.getApplicationInfo().flags & ApplicationInfo.FLAG_ALLOW_BACKUP);
        check(context, R.xml.backup_rules, "full-backup-content");
        check(context, R.xml.data_extraction_rules, "cloud-backup");
        check(context, R.xml.data_extraction_rules, "device-transfer");
    }

    private void check(Context context, int resource, String section) throws Exception {
        Set<String> missing = new HashSet<>(Arrays.asList("root", "file", "database", "sharedpref",
                "external", "device_root", "device_file", "device_database", "device_sharedpref"));
        try (XmlResourceParser xml = context.getResources().getXml(resource)) {
            boolean inside = false;
            while (xml.next() != XmlResourceParser.END_DOCUMENT) {
                if (xml.getEventType() == XmlResourceParser.END_TAG && section.equals(xml.getName())) break;
                if (xml.getEventType() != XmlResourceParser.START_TAG) continue;
                if (section.equals(xml.getName())) inside = true;
                if (inside && "exclude".equals(xml.getName())
                        && ".".equals(xml.getAttributeValue(null, "path"))) {
                    missing.remove(xml.getAttributeValue(null, "domain"));
                }
            }
        }
        assertTrue(section + " missing " + missing, missing.isEmpty());
    }
}
